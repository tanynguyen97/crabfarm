//! Wrapper mode (DESIGN sections 2, 5, 9, 10): cargo calls
//! `crabfarm <rustc> <args...>` for every rustc invocation. The wrapper
//! classifies it, and either runs rustc itself (passthrough, always the
//! fallback) or hands the job to the local node.
//!
//! Every failure of the farm side ends in a local run, never in a build error.

use crate::config::{self, Config, RemoteIncremental};
use crate::ipc;
use crate::paths::host_style;
use crate::proto::{JobId, LocalReason, Message};
use crate::rustc_args::{self, ClassifyOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

mod capture;
mod environment;
mod local_library;
mod publication;
mod submission;
mod toolchain;

#[cfg(test)]
use environment::{blocked_env, build_env_names_from_out_dir};
pub use environment::{
    build_script_output_file, extra_filename, forwarded_env, is_forwarded, missing_env_deps,
    parse_build_env_names,
};
use submission::{close_ipc, submit};
use toolchain::{toolchain_id, version_probe};

/// Short repository display name for activity metadata: the basename of the
/// Git worktree root containing `start` (walking ancestors, no git process),
/// else the basename of `start` itself. Never a full path.
pub(super) fn repo_name_for(start: &Path) -> Option<String> {
    for ancestor in start.ancestors() {
        if ancestor.join(".git").exists() {
            return crate::proto::sanitize_repo_name(
                ancestor
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned()),
            );
        }
    }
    crate::proto::sanitize_repo_name(start.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// Run one wrapper invocation; the return value is the process exit code.
pub fn run(rustc: &str, args: &[String]) -> i32 {
    let debug = std::env::var_os("CRABFARM_LOG").is_some();
    // `clippy-driver` and any other compiler driver behind RUSTC_WRAPPER run
    // here: the peers only have `rustc`, so a remote run would lint nothing.
    if !is_plain_rustc(rustc) {
        if debug {
            eprintln!("crabfarm: local (not rustc)");
        }
        return adaptive_passthrough(rustc, args, LocalReason::NonRustcDriver);
    }
    let Ok(data_dir) = config::data_dir() else {
        return passthrough(rustc, args);
    };

    if args
        .iter()
        .any(|a| a == "-vV" || a == "--version" || a == "-V")
    {
        return version_probe(rustc, args, &data_dir);
    }
    // No node running: nothing to gain from classifying.
    if !ipc::port_path(&data_dir).exists() {
        return passthrough(rustc, args);
    }
    // An earlier wrapper found the node silent a moment ago: do not pay the
    // 30 s wait again for every rustc call while it is frozen (CF-25).
    if ipc::unresponsive_until(&data_dir).is_some() {
        if debug {
            eprintln!("crabfarm: local (the node did not answer recently)");
        }
        return passthrough(rustc, args);
    }
    let Ok(expanded) = rustc_args::expand_argfiles(args) else {
        return passthrough(rustc, args);
    };
    let Ok(cwd) = std::env::current_dir() else {
        return passthrough(rustc, args);
    };
    let cwd = logical_cwd(cwd);
    let Some(tc) = toolchain_id(rustc, &data_dir, &cwd) else {
        return passthrough(rustc, args);
    };
    let cfg = Config::load(&data_dir).unwrap_or_default();
    let opts = ClassifyOptions {
        host_triple: &tc.host,
        cwd: &cwd,
        style: host_style(),
        strip_incremental: cfg.remote_incremental == RemoteIncremental::Strip,
    };
    match rustc_args::classify_typed(&expanded, &opts) {
        Err(rejection) => {
            let why = &rejection.why;
            if debug {
                eprintln!("crabfarm: local ({why})");
            }
            if rejection.reason == LocalReason::Incremental
                && let Some(code) =
                    local_library::track(rustc, args, &expanded, &opts, &cfg, &data_dir)
            {
                return code;
            }
            adaptive_passthrough(rustc, args, rejection.reason)
        }
        Ok(cand) => {
            if cand.links_executable
                && (!cfg.remote_linking || rustc_args::has_incremental(&expanded))
            {
                return adaptive_passthrough(rustc, args, LocalReason::Linking);
            }
            if !cand.artifacts.complete || cand.artifacts.dep_info.is_none() {
                return adaptive_passthrough(rustc, args, LocalReason::UnsupportedInvocation);
            }
            let out_dir_env = std::env::var("OUT_DIR").ok();
            if rustc_args::is_build_script_probe(&cand, out_dir_env.as_deref()) {
                if debug {
                    eprintln!("crabfarm: local (build-script probe inside OUT_DIR)");
                }
                return passthrough(rustc, args);
            }
            submit(rustc, args, cand, tc, &cfg, &data_dir, &cwd, &expanded)
        }
    }
}

/// The working directory spelled the way cargo spells its own paths (CF-29).
/// `current_dir` returns the real path, while cargo's `CARGO_MANIFEST_DIR` and
/// `--out-dir` keep the symlinked spelling (macOS temp and home folders live
/// under `/var` and `/private/var`). A relative crate path joined onto the real
/// cwd then names a different spelling than the package files collected under
/// the manifest dir, and the peer finds no source file. When an ancestor of the
/// manifest dir is the same directory as the cwd, that ancestor is used. Only
/// Unix has such spellings; elsewhere the cwd is returned unchanged.
fn logical_cwd(cwd: PathBuf) -> PathBuf {
    if !cfg!(unix) {
        return cwd;
    }
    let Some(manifest) = std::env::var_os("CARGO_MANIFEST_DIR") else {
        return cwd;
    };
    for anc in Path::new(&manifest).ancestors() {
        if anc.is_absolute() && std::fs::canonicalize(anc).is_ok_and(|c| c == cwd) {
            return anc.to_path_buf();
        }
    }
    cwd
}

/// True when the program's file stem is `rustc` (also `rustc.exe`).
pub fn is_plain_rustc(program: &str) -> bool {
    Path::new(program)
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("rustc"))
}

/// A local run preserves the configured inner cache wrapper and policy snapshot.
type LocalCachePolicy = (
    rustc_args::RemoteCandidate,
    crabfarm_compiler::cache_paths::Roots,
);

fn local_command_with_policy(
    rustc: &str,
    args: &[String],
    policy: Option<&LocalCachePolicy>,
) -> Command {
    let mut effective = Vec::new();
    if let Some((candidate, roots)) = policy {
        // Match rustc's remapped-source metadata bit: the peer remaps its
        // sandbox drive/root back to this source root, even when source text
        // ends up at the identical client path.
        let source_root = candidate.input.root();
        effective.extend([
            "--remap-path-prefix".into(),
            format!("{}={}", source_root.path, source_root.path),
        ]);
        effective.extend(crabfarm_compiler::cache_paths::local_remaps(roots));
        effective.extend(rustc_args::render_args(&candidate.args, &|p| {
            p.path.clone()
        }));
    } else {
        effective.extend_from_slice(args);
    }
    let local_link = (|| {
        let dir = config::data_dir().ok()?;
        if !Config::load(&dir).ok()?.remote_linking {
            return None;
        }
        let cwd = std::env::current_dir().ok()?;
        let expanded = rustc_args::expand_argfiles(args).ok()?;
        if rustc_args::has_incremental(&expanded) {
            return None;
        }
        let candidate = rustc_args::classify_typed(
            &expanded,
            &ClassifyOptions {
                host_triple: crabfarm_compiler::msvc_linking::TARGET,
                cwd: &cwd,
                style: host_style(),
                strip_incremental: false,
            },
        )
        .ok()?;
        if !candidate.links_executable {
            return None;
        }
        let profile = crabfarm_compiler::msvc_linking::discover(Path::new(rustc)).ok()?;
        if !candidate.args.iter().any(|arg| {
            matches!(arg, crate::proto::Arg::PrefixedPath { prefix, path }
            if prefix.ends_with("linker=") && profile.matches_linker(&path.path))
        }) {
            return None;
        }
        Some(profile)
    })();
    if let Some(profile) = &local_link {
        effective.extend(profile.args());
    }
    let args = &effective;
    let inner = std::env::var(crate::cargo_cmd::INNER_WRAPPER_ENV)
        .ok()
        .filter(|w| {
            !w.is_empty()
                && !crate::cargo_cmd::is_crabfarm(w, std::env::current_exe().ok().as_deref())
        });
    let mut command = match inner {
        Some(w) => {
            let mut c = Command::new(w);
            c.arg(rustc).args(args);
            c
        }
        None => {
            let mut c = Command::new(rustc);
            c.args(args);
            c
        }
    };
    if let Some(profile) = local_link {
        // Discovery already validated the short list of absolute native roots.
        let _ = profile.configure(&mut command);
    }
    command
}

/// Compute the policy without contacting the node; fallback has identical semantics.
fn local_cache_policy(rustc: &str, args: &[String]) -> Option<LocalCachePolicy> {
    if !is_plain_rustc(rustc)
        || args
            .iter()
            .any(|a| a == "-vV" || a == "--version" || a == "-V")
    {
        return None;
    }
    let dir = config::data_dir().ok()?;
    let cfg = Config::load(&dir).ok()?;
    if !cfg.cache_worktrees {
        return None;
    }
    let expanded = rustc_args::expand_argfiles(args).ok()?;
    let cwd = logical_cwd(std::env::current_dir().ok()?);
    let tc = toolchain_id(rustc, &dir, &cwd)?;
    let client_cwd = crate::proto::ClientPath::from_local(&cwd, &cwd)?;
    crabfarm_compiler::cache_paths::invocation_policy(
        &expanded,
        &tc,
        &client_cwd,
        &forwarded_env(std::env::vars(), &cfg.forward_env),
    )
}

/// Run rustc with inherited stdio.
fn passthrough(rustc: &str, args: &[String]) -> i32 {
    if let Some(policy) = local_cache_policy(rustc, args) {
        return capture::run_local_capturing_with_policy(
            rustc,
            args,
            &std::collections::HashSet::new(),
            Some(policy),
        )
        .0;
    }
    match local_command_with_policy(rustc, args, None).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("crabfarm: could not run {rustc}: {e}");
            1
        }
    }
}

/// Local-only compilers join the node's queue in Adaptive mode. Arguments and
/// environment never leave this wrapper, and the configured inner wrapper is
/// retained. Version/probe invocations must not wait behind the compilation
/// whose build script is asking the probe.
fn adaptive_passthrough(rustc: &str, args: &[String], reason: LocalReason) -> i32 {
    if args.iter().any(|a| {
        matches!(a.as_str(), "-vV" | "-V" | "--version" | "--print") || a.starts_with("--print=")
    }) {
        return passthrough(rustc, args);
    }
    let Ok(dir) = config::data_dir() else {
        return passthrough(rustc, args);
    };
    if !Config::load(&dir).is_ok_and(|cfg| cfg.build_mode() == config::BuildMode::Adaptive)
        || ipc::unresponsive_until(&dir).is_some()
    {
        return passthrough(rustc, args);
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return passthrough(rustc, args);
    };
    let Ok(mut conn) = rt.block_on(ipc::connect(&dir)) else {
        return passthrough(rustc, args);
    };
    let crate_name = args
        .windows(2)
        .find(|pair| pair[0] == "--crate-name")
        .map(|pair| pair[1].clone())
        .unwrap_or_else(|| "local_compiler".to_string());
    let mut id = [0u8; 16];
    rand::fill(&mut id[..]);
    if rt
        .block_on(
            conn.send(&Message::QueueLocal {
                job_id: JobId(id),
                crate_name,
                reason,
                repo_name: std::env::current_dir()
                    .ok()
                    .and_then(|cwd| repo_name_for(&cwd)),
            }),
        )
        .is_err()
    {
        return passthrough(rustc, args);
    }
    loop {
        match rt.block_on(ipc::recv_outcome(&mut conn, ipc::NODE_SILENCE_LIMIT)) {
            ipc::Recv::Frame(m) => match *m {
                Message::Keepalive => {}
                Message::RunLocal { .. } => break,
                _ => {
                    rt.block_on(close_ipc(conn));
                    return passthrough(rustc, args);
                }
            },
            ipc::Recv::TimedOut => {
                ipc::mark_unresponsive(&dir);
                rt.block_on(close_ipc(conn));
                return passthrough(rustc, args);
            }
            ipc::Recv::Closed => {
                rt.block_on(close_ipc(conn));
                return passthrough(rustc, args);
            }
        }
    }
    let code = passthrough(rustc, args);
    let _ = rt.block_on(conn.send(&Message::LocalDone {
        code,
        produces: Vec::new(),
        capture: None,
    }));
    rt.block_on(close_ipc(conn));
    code
}

#[cfg(test)]
use crate::proto::EnvValue;
#[cfg(test)]
use capture::{Tee, is_skipped_notice, notice_key, pump};
#[cfg(test)]
use environment::learn_env_deps_with;
#[cfg(test)]
use std::collections::HashSet;
#[cfg(test)]
mod tests;
