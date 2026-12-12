//! Sandbox materialization and cancellable, timed compiler execution.

use super::command::{checked_link_args, dylib_install_name_args, is_build_var};
use super::outputs::{Emitter, Line, sandbox_needles, spawn_reader};
use super::portable::{Portable, is_rust_source};
use super::sandbox::{
    DirGuard, RunningGuard, job_hex, remove_job_dir, sandbox_path, validate_paths,
};
use super::sandbox::{real_jobs_dir, spec_paths, validate_spec};
use super::{ExecAborted, ExecContext, ExecEvent};
use crate::guard;
use crate::paths::SandboxMap;
use crate::proto::{BlobHash, ClientPath, EnvValue, JobSpec};
use crate::rewrite::Rewriter;
use crate::toolchain::Installed;
use anyhow::{Context, bail};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::sync::mpsc;

/// Materialize the sandbox (all inputs must be in the store now), run rustc
/// (`toolchain.rustc`) with mapped args + remaps + jobserver, stream events to
/// `events`, collect outputs from the mapped out-dir, delete the sandbox.
/// `cancel` aborts the job (kills only the rustc child it spawned).
///
/// Errors: `ExecAborted::{Timeout, Cancelled}` (downcastable) when stopped from
/// outside; any other error is an infrastructure failure. A rustc that exits
/// with a nonzero code is NOT an error: it yields `Exit(code)`.
pub async fn run(
    ctx: &ExecContext<'_>,
    spec: &JobSpec,
    toolchain: &Installed,
    events: tokio::sync::mpsc::Sender<ExecEvent>,
    cancel: tokio_util::sync::CancellationToken,
) -> anyhow::Result<()> {
    let job_dir = real_jobs_dir(&ctx.jobs_dir).join(job_hex(ctx.owner, &spec.job_id));
    let map = SandboxMap::new(job_dir.join("r"));
    validate_spec(
        spec,
        ctx.accept_env,
        ctx.accept_build_env,
        &toolchain.id.host,
        &ctx.jobs_dir,
    )?;
    validate_paths(spec, &map)?;
    // Claimed before anything is deleted: a duplicate (owner, id) must not wipe
    // the sandbox of the job that is running.
    let _running = RunningGuard::claim(ctx, spec)?;
    // The inputs stay in the store while this job runs, whatever other jobs
    // delete or evict. Dropped after the `no_retain` cleanup below, which then
    // takes effect right away.
    let _pin = ctx.store.pin(ctx.owner, spec.inputs.iter().map(|i| i.hash));
    let mut guard = DirGuard(job_dir.clone(), ctx.cleanup, true);
    // A directory left by a crashed run would leak old files into this job.
    let _ = std::fs::remove_dir_all(&job_dir);

    let result = run_in_sandbox(ctx, spec, toolchain, &events, &cancel, &map).await;

    remove_job_dir(&job_dir, ctx.cleanup).await;
    guard.2 = false;
    if spec.no_retain {
        for i in &spec.inputs {
            let _ = ctx.store.remove(ctx.owner, &i.hash);
        }
    }
    result
}

async fn run_in_sandbox(
    ctx: &ExecContext<'_>,
    spec: &JobSpec,
    toolchain: &Installed,
    events: &mpsc::Sender<ExecEvent>,
    cancel: &tokio_util::sync::CancellationToken,
    map: &SandboxMap,
) -> anyhow::Result<()> {
    let contract = crabfarm_compiler::artifacts::ExactOutputContract::for_job(spec)?;
    let preparation_started = std::time::Instant::now();
    let link_profile = if let Some(expected) = spec.link_profile {
        let profile =
            super::blocking_io(|| crabfarm_compiler::msvc_linking::discover(&toolchain.rustc))?;
        anyhow::ensure!(
            profile.fingerprint == expected,
            "link profile changed before execution"
        );
        Some(profile)
    } else {
        None
    };
    let style = spec.cwd.style;
    let remaps = map.remaps(spec_paths(spec));
    let mut compiler_spec = spec.clone();
    if let Some(profile) = &link_profile {
        for arg in &mut compiler_spec.args {
            if let crate::proto::Arg::PrefixedPath { prefix, path } = arg
                && prefix.ends_with("linker=")
            {
                *path = ClientPath::from_local(&profile.linker, std::path::Path::new("."))
                    .context("invalid local linker path")?;
            }
        }
    }
    let mut job_args = checked_link_args(&compiler_spec, map, toolchain, &ctx.jobs_dir)?;
    let mut compiler_remaps = remaps.clone();
    let portable = Portable::prepare(spec, map, &mut job_args, &mut compiler_remaps)?;

    // 1. Materialize inputs.
    let mut input_info: HashMap<ClientPath, (BlobHash, u64)> = HashMap::new();
    let mut written: u64 = 0;
    for input in &spec.inputs {
        if cancel.is_cancelled() {
            return Err(anyhow::Error::from(ExecAborted::Cancelled));
        }
        let dst = sandbox_path(map, &input.path)?;
        let input = input.clone();
        // Use the borrowed execution scope so this work cannot outlive the
        // tracked job, its sandbox, or its lifetime input pins.
        let size = super::blocking_io(|| -> anyhow::Result<u64> {
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let data = ctx.store.get(ctx.owner, &ctx.key, &input.hash)?;
            if let Some(portable) = &portable
                && is_rust_source(&input.path.path)
            {
                portable.validate_source(&data)?;
            }
            let size = data.len() as u64;
            if written.saturating_add(size) > guard::MAX_MATERIALIZED_BYTES {
                bail!("job inputs exceed {} bytes", guard::MAX_MATERIALIZED_BYTES);
            }
            if spec.link_profile.is_some() && input.path.path.ends_with(".rlib") {
                crabfarm_compiler::msvc_linking::verify_rust_rlib(&data)?;
            }
            std::fs::write(&dst, &data)?;
            #[cfg(unix)]
            if input.executable {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755))?;
            }
            Ok(size)
        })?;
        written += size;
        input_info.insert(input.path, (input.hash, size));
        // Large jobs have hundreds of files; let other tasks run in between.
        tokio::task::yield_now().await;
    }
    for d in spec.dirs.iter().chain([&spec.out_dir, &spec.cwd]) {
        let dir = sandbox_path(map, d)?;
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    }

    // 2. Arguments: our remaps first, so the user's own remaps (later) win.
    let mut args: Vec<String> = Vec::new();
    for (from, to) in &compiler_remaps {
        args.push("--remap-path-prefix".into());
        args.push(format!("{from}={to}"));
    }
    if !spec.cache_paths.is_empty() {
        args.push("--remap-path-scope=all".into());
    }
    for (physical, logical) in &spec.cache_paths {
        args.push("--remap-path-prefix".into());
        args.push(format!("{}={}", map.render(physical), logical.path));
    }
    if let Some(profile) = &link_profile {
        args.extend(profile.args());
    }
    args.extend(job_args);
    args.extend(dylib_install_name_args(spec));
    let link_repro = if link_profile.is_some() {
        let dir = map.root.parent().context("missing job root")?.join("link");
        std::fs::create_dir(&dir)?;
        args.push(format!("-Clink-arg=/linkrepro:{}", dir.display()));
        Some(dir.join("repro.tar"))
    } else {
        None
    };

    let mut diagnostic_remaps = remaps;
    diagnostic_remaps.extend(
        spec.cache_paths
            .iter()
            .map(|(physical, logical)| (logical.path.clone(), physical.path.clone())),
    );
    let rewriter = Rewriter {
        pairs: diagnostic_remaps,
        client_windows: style == crate::proto::PathStyle::Windows,
    };

    // 3. Environment and process. Bound the Windows command line after sandbox
    // expansion, including the executable, quoting, spaces and NUL. Doubling
    // every UTF-16 unit covers worst-case quote/backslash escaping; short jobs
    // can keep direct arguments. Cross-style remaps always use a response file.
    let windows_response = cfg!(windows)
        && std::iter::once(toolchain.rustc.to_string_lossy().as_ref())
            .chain(args.iter().map(String::as_str))
            .map(|arg| 2 * arg.encode_utf16().count() + 3)
            .sum::<usize>()
            >= 32_767;
    let mut cmd = std::process::Command::new(&toolchain.rustc);
    if portable.is_some() || windows_response {
        anyhow::ensure!(
            args.iter().all(|arg| !arg.contains(['\r', '\n'])),
            super::CrossStyleRefusal::Arguments
        );
        let response = map
            .root
            .parent()
            .context("missing job root")?
            .join("rustc.args");
        // Rustc expects one UTF-8 argument per line, without shell quoting.
        std::fs::write(&response, args.join("\n"))?;
        cmd.arg(format!("@{}", response.display()));
    } else {
        cmd.args(&args);
    }
    cmd.current_dir(sandbox_path(map, &spec.cwd)?);
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        if !k.to_str().is_some_and(is_build_var) {
            cmd.env(k, v);
        }
    }
    for (k, v) in &spec.env {
        match v {
            EnvValue::Plain(s) => cmd.env(k, s),
            EnvValue::Path(p) => cmd.env(k, map.render(p)),
        };
    }
    if let Some(profile) = &link_profile {
        profile.configure(&mut cmd)?;
    }
    // After the environment: configure() sets the MAKEFLAGS family.
    let jobserver = ctx.jobserver.snapshot();
    jobserver.configure(&mut cmd);
    crate::proctree::configure(&mut cmd);
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let sandbox_elapsed = preparation_started.elapsed();
    let compiler_started = std::time::Instant::now();
    let mut child = cmd.spawn().with_context(|| {
        format!(
            "spawn rustc for {}",
            crate::proto::log_safe(&spec.crate_name)
        )
    })?;
    // Everything rustc starts (linker, cc) is killed with it.
    let mut tree = match crate::proctree::ProcessTree::adopt(&child) {
        Ok(t) => t,
        Err(e) => {
            let _ = child.kill().await;
            return Err(e.context("track the rustc process tree"));
        }
    };
    let stdout = child.stdout.take().context("no stdout pipe")?;
    let stderr = child.stderr.take().context("no stderr pipe")?;
    let (tx, mut rx) = mpsc::channel::<Line>(64);
    let readers = [
        spawn_reader(stdout, tx.clone(), false),
        spawn_reader(stderr, tx, true),
    ];
    // Even an externally dropped execution future must stop its pipe readers.
    struct Readers([tokio::task::JoinHandle<()>; 2]);
    impl Drop for Readers {
        fn drop(&mut self) {
            for reader in &self.0 {
                reader.abort();
            }
        }
    }
    let mut readers = Readers(readers);

    let deadline = tokio::time::Instant::now() + ctx.timeout;
    let mut em = Emitter {
        diagnostics: Default::default(),
        output_bytes: 0,
        contract,
        cancel,
        deadline,
        ctx,
        spec,
        map,
        rewriter: &rewriter,
        portable: portable.as_ref(),
        events,
        emitted: HashMap::new(),
        needles: sandbox_needles(map),
        stored: Vec::new(),
    };

    let mut held_link_stderr = Vec::new();
    let outcome = async {
        em.send(ExecEvent::Started).await?;
        em.send(ExecEvent::Timing {
            stage: crate::proto::TimingStage::SandboxPreparation,
            elapsed_ms: sandbox_elapsed.as_millis() as u64,
        })
        .await?;
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(anyhow::Error::from(ExecAborted::Cancelled)),
                _ = tokio::time::sleep_until(deadline) => return Err(anyhow::Error::from(ExecAborted::Timeout)),
                line = rx.recv() => match line {
                    Some(Line::Err(l)) => {
                        em.diagnostics.admit(l.len())?;
                        if link_profile.is_some() { held_link_stderr.push(l); }
                        else { em.stderr_line(&l).await?; }
                    },
                    Some(Line::Out(l)) => { em.diagnostics.admit(l.len())?; em.send(ExecEvent::Stdout(rewriter.text(&l))).await?; },
                    Some(Line::Oversized) => bail!("diagnostic line exceeds budget"),
                    None => break,
                },
            }
        }
        // Reap only after draining the pipes: cancellation must still be
        // able to kill the owned process group if a child holds a pipe open.
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(anyhow::Error::from(ExecAborted::Cancelled)),
            _ = tokio::time::sleep_until(deadline) => Err(anyhow::Error::from(ExecAborted::Timeout)),
            st = child.wait() => Ok((st.context("wait for rustc")?, compiler_started.elapsed())),
        }
    }
    .await;

    let (status, compiler_elapsed) = match outcome {
        Ok(s) => s,
        Err(e) => {
            // Kill only the tree of the child this call spawned.
            tree.kill();
            let _ = child.kill().await;
            for r in &mut readers.0 {
                r.abort();
                let _ = r.await;
            }
            return Err(e);
        }
    };
    for reader in &mut readers.0 {
        let _ = reader.await;
    }
    tree.finished();
    let code = status.code().unwrap_or(-1);
    em.send(ExecEvent::Timing {
        stage: crate::proto::TimingStage::Compiler,
        elapsed_ms: compiler_elapsed.as_millis() as u64,
    })
    .await?;

    if code == 0
        && let (Some(profile), Some(archive)) = (&link_profile, &link_repro)
    {
        super::blocking_io(|| {
            crabfarm_compiler::msvc_linking::verify_archive_with_dependencies(
                profile,
                archive,
                &map.root,
                &spec.inputs,
            )
        })?;
    }
    for line in held_link_stderr {
        em.stderr_line(&line).await?;
    }

    // 4. Outputs. After a failed compile the out-dir only holds partial files
    // that cargo would ignore, so nothing is collected.
    if code == 0 {
        let out_root = sandbox_path(map, &spec.out_dir)?;
        let mut files: Vec<PathBuf> = walkdir::WalkDir::new(&out_root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .collect();
        files.sort();
        for f in files {
            let Some(client) = map.from_sandbox(&f, style) else {
                continue;
            };
            let size = std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
            let data = super::blocking_io(|| crabfarm_compiler::artifacts::read_output(&f))
                .context("read output")?;
            // Unchanged inputs living in the out-dir (dependency rlibs in
            // `deps/`) are not outputs.
            if let Some((h, sz)) = input_info.get(&client)
                && *sz == size
                && BlobHash::of(&data) == *h
            {
                continue;
            }
            // `.d` content changes through rewriting, so compare what would be sent.
            let sent = if client.path.ends_with(".d") {
                em.dep_info(&data).into_bytes()
            } else {
                data.clone()
            };
            if em.emitted.get(&client) == Some(&BlobHash::of(&sent)) {
                continue;
            }
            em.output(client, data).await?;
        }
    }
    if code == 0
        && let Some(contract) = &em.contract
    {
        contract.finish()?;
    }
    em.send(ExecEvent::Exit(code)).await
}
