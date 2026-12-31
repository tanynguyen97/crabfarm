//! `crabfarm js`: pinned esbuild transform and seamless worker setup (DESIGN section 17).

use super::cli::{JsCmd, JsWorkerCmd};
use anyhow::{bail, ensure};
use crabfarm_compiler::esbuild::{
    Limits, Loader, Outcome, Target, TimedOut, Transform, TrustedTool, check_output_target,
    identify, publish_output, read_source_bytes, transform,
};
use crabfarm_management::settings::{self, ApplyOutcome};
use crabfarm_net::ipc;
use crabfarm_platform::config::{self, Config, EsbuildToolConfig};
use crabfarm_protocol::proto::{
    BlobHash, ClientPath, EsbuildOutcome, EsbuildTaskSpec, JobId, JsLoader, JsTarget,
    MAX_ESBUILD_OUTPUT_BYTES, MAX_ESBUILD_TIMEOUT_SECS, Message,
};
use crabfarm_storage::cas::{Assembler, AssemblyBudget, chunks};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Exit status of a usage, identity, input or I/O error.
const EXIT_ERROR: i32 = 2;
/// Exit status of a tool that did not finish in time and was killed.
const EXIT_TIMEOUT: i32 = 3;
static IPC_OUTPUT_BUDGET: AssemblyBudget = AssemblyBudget::new(4, MAX_ESBUILD_OUTPUT_BYTES as u64);

pub(super) fn run(cmd: JsCmd) -> anyhow::Result<i32> {
    // Every failure of this command family is reported here, with a status of
    // its own: 1 is left to esbuild's own failure.
    Ok(match run_inner(cmd) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("crabfarm: {e:#}");
            if e.downcast_ref::<TimedOut>().is_some() {
                EXIT_TIMEOUT
            } else {
                EXIT_ERROR
            }
        }
    })
}

fn run_inner(cmd: JsCmd) -> anyhow::Result<i32> {
    match cmd {
        JsCmd::Pin { esbuild, save } => {
            let abs = std::path::absolute(esbuild)?;
            let id = identify(&abs)?;
            println!("version={}", id.version);
            println!("blake3={}", id.blake3);
            if save {
                let data_dir = config::data_dir()?;
                save_and_reload(
                    &data_dir,
                    &EsbuildToolConfig {
                        path: abs,
                        version: id.version,
                        blake3: id.blake3,
                    },
                )?;
            } else {
                eprintln!(
                    "crabfarm: this records the binary as it is on disk now; pin only a binary you already trust"
                );
            }
            Ok(0)
        }
        JsCmd::Worker { cmd } => run_worker(cmd),
        JsCmd::Transform {
            esbuild,
            esbuild_version,
            esbuild_blake3,
            loader,
            target,
            sourcemap,
            out,
            timeout_secs,
            farm,
            source,
        } => {
            let data_dir = config::data_dir()?;
            let tool = resolve_tool(&data_dir, esbuild, esbuild_version, esbuild_blake3)?;
            let loader = Loader::parse(&loader).expect("clap restricts the loader");
            let target = Target::parse(&target)?;
            let inline_sourcemap = sourcemap.is_some();
            let request = Transform {
                source: &source,
                loader,
                target,
                inline_sourcemap,
                output: &out,
            };
            let limits = Limits {
                timeout: Duration::from_secs(timeout_secs),
                ..Limits::default()
            };
            if farm
                && timeout_secs <= MAX_ESBUILD_TIMEOUT_SECS
                && let Some(outcome) = try_farm(
                    &data_dir,
                    &tool,
                    &source,
                    &out,
                    loader,
                    target,
                    inline_sourcemap,
                    timeout_secs,
                    &limits,
                )?
            {
                return Ok(report(outcome, &out));
            }
            Ok(report(transform(&tool, &request, &limits)?, &out))
        }
    }
}

fn save_and_reload(data_dir: &Path, entry: &EsbuildToolConfig) -> anyhow::Result<()> {
    settings::save_esbuild_tool(data_dir, entry)?;
    match settings::apply(data_dir)? {
        ApplyOutcome::Applied => {
            eprintln!(
                "crabfarm: pinned esbuild {} and reloaded the running node",
                entry.version
            );
        }
        ApplyOutcome::SavedForNextStart => {
            eprintln!(
                "crabfarm: pinned esbuild {} (saved for next node start)",
                entry.version
            );
        }
    }
    Ok(())
}

fn run_worker(cmd: JsWorkerCmd) -> anyhow::Result<i32> {
    let data_dir = config::data_dir()?;
    match cmd {
        JsWorkerCmd::Add { esbuild } => {
            let abs = std::path::absolute(esbuild)?;
            let id = identify(&abs)?;
            let entry = EsbuildToolConfig {
                path: abs,
                version: id.version,
                blake3: id.blake3,
            };
            save_and_reload(&data_dir, &entry)?;
            println!("version={}", entry.version);
            println!("blake3={}", entry.blake3);
            Ok(0)
        }
        JsWorkerCmd::List => {
            let cfg = Config::load(&data_dir).unwrap_or_default();
            if cfg.esbuild_tools.is_empty() {
                println!(
                    "No pinned esbuild tools configured. Add one with: crabfarm js worker add <esbuild>"
                );
                return Ok(0);
            }
            for entry in &cfg.esbuild_tools {
                let status = TrustedTool::new(&entry.path, &entry.version, &entry.blake3)
                    .and_then(|tool| tool.verify())
                    .map(|()| "ok")
                    .unwrap_or("invalid");
                println!(
                    "{status:7}  {:12}  {}  {}",
                    entry.version,
                    &entry.blake3[..entry.blake3.len().min(12)],
                    entry.path.display()
                );
            }
            Ok(0)
        }
        JsWorkerCmd::Remove { version } => {
            if !settings::remove_esbuild_tool(&data_dir, &version)? {
                println!("No pinned esbuild tool found for version {version}.");
                return Ok(0);
            }
            match settings::apply(&data_dir)? {
                ApplyOutcome::Applied => {
                    println!("Removed esbuild {version} and reloaded the running node.");
                }
                ApplyOutcome::SavedForNextStart => {
                    println!("Removed esbuild {version} (saved for next node start).");
                }
            }
            Ok(0)
        }
    }
}

fn same_canonical_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

fn resolve_tool(
    data_dir: &Path,
    esbuild: Option<PathBuf>,
    version: Option<String>,
    blake3: Option<String>,
) -> anyhow::Result<TrustedTool> {
    // Explicit triple: identical to the original strict contract.
    if let (Some(path), Some(ver), Some(hash)) = (&esbuild, &version, &blake3) {
        return TrustedTool::new(&std::path::absolute(path)?, ver, hash);
    }
    ensure!(
        blake3.is_none(),
        "pass --esbuild, --esbuild-version, and --esbuild-blake3 together, or save a pin with `crabfarm js worker add <path>`"
    );

    let tools = Config::load(data_dir).unwrap_or_default().esbuild_tools;
    let entry = match (esbuild, version) {
        (Some(path), Some(ver)) => {
            let abs = std::path::absolute(path)?;
            tools
                .into_iter()
                .find(|e| e.version == ver && same_canonical_path(&e.path, &abs))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "no saved pin matches {} ({ver}); run `crabfarm js worker add <path>` or pass --esbuild-blake3",
                        abs.display()
                    )
                })?
        }
        (Some(path), None) => {
            let abs = std::path::absolute(path)?;
            tools
                .into_iter()
                .find(|e| same_canonical_path(&e.path, &abs))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "no saved pin matches {}; run `crabfarm js worker add <path>` or pass --esbuild-version and --esbuild-blake3",
                        abs.display()
                    )
                })?
        }
        (None, Some(ver)) => tools
            .into_iter()
            .find(|e| e.version == ver)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no saved pin matches version {ver}; run `crabfarm js worker add <path>`"
                )
            })?,
        (None, None) => match tools.len() {
            1 => tools.into_iter().next().expect("single tool"),
            0 => bail!(
                "no pinned esbuild configured; run `crabfarm js worker add <path>` or pass --esbuild, --esbuild-version, and --esbuild-blake3"
            ),
            _ => bail!(
                "multiple pinned esbuild versions configured; pass --esbuild-version (see `crabfarm js worker list`)"
            ),
        },
    };
    TrustedTool::new(&entry.path, &entry.version, &entry.blake3)
}

fn path_blocked_by_policy(cfg: &Config, source: &Path) -> bool {
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let abs = std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf());
    let Some(client) = ClientPath::from_local(&abs, &cwd) else {
        // Unrepresentable paths stay local defensively.
        return true;
    };
    crabfarm_node::submitter::under_prefix(&cfg.local_only, &client)
        || crabfarm_node::submitter::under_prefix(&cfg.sensitive, &client)
}

#[allow(clippy::too_many_arguments)]
fn try_farm(
    data_dir: &Path,
    tool: &TrustedTool,
    source: &Path,
    out: &Path,
    loader: Loader,
    target: Target,
    inline_sourcemap: bool,
    timeout_secs: u64,
    limits: &Limits,
) -> anyhow::Result<Option<Outcome>> {
    check_output_target(source, out, tool.path())?;
    if let Ok(cfg) = Config::load(data_dir)
        && path_blocked_by_policy(&cfg, source)
    {
        return Ok(None);
    }
    let (sourcefile, bytes) = read_source_bytes(source, limits.max_source_bytes)?;
    let spec = EsbuildTaskSpec {
        job_id: JobId(rand::random()),
        version: tool.expected().version.clone(),
        loader: match loader {
            Loader::Js => JsLoader::Js,
            Loader::Jsx => JsLoader::Jsx,
            Loader::Ts => JsLoader::Ts,
            Loader::Tsx => JsLoader::Tsx,
        },
        target: match target {
            Target::Esnext => JsTarget::Esnext,
            Target::Es(year) => JsTarget::Es(year),
        },
        sourcefile,
        inline_sourcemap,
        source_hash: BlobHash::of(&bytes),
        source_size: bytes.len() as u64,
        timeout_secs,
    };

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = rt.block_on(send_farm_request(data_dir, spec, bytes));
    match result {
        Ok(Some((EsbuildOutcome::Ok { .. }, stderr, output))) => {
            publish_output(out, &output)?;
            Ok(Some(Outcome::Published {
                bytes: output.len(),
                diagnostics: stderr,
            }))
        }
        Ok(Some((EsbuildOutcome::ToolFailed { code }, stderr, _))) => {
            Ok(Some(Outcome::ToolFailed {
                code,
                diagnostics: stderr,
            }))
        }
        Ok(None) | Err(_) => Ok(None),
    }
}

async fn send_farm_request(
    data_dir: &Path,
    spec: EsbuildTaskSpec,
    bytes: Vec<u8>,
) -> anyhow::Result<Option<(EsbuildOutcome, String, Vec<u8>)>> {
    let mut conn = match ipc::connect(data_dir).await {
        Ok(conn) => conn,
        Err(_) => return Ok(None),
    };
    let source_hash = spec.source_hash;
    conn.send(&Message::SubmitEsbuild {
        spec,
        repo_name: None,
    })
    .await?;
    if !bytes.is_empty() {
        for (offset, last, data) in chunks(&bytes) {
            conn.send(&Message::BlobChunk {
                hash: source_hash,
                offset,
                last,
                data,
            })
            .await?;
        }
    }
    let Some(reply) = conn.recv().await? else {
        return Ok(None);
    };
    let (outcome, stderr) = match reply {
        Message::EsbuildDone {
            outcome,
            stderr,
            remote_peer,
            ..
        } => {
            if remote_peer.is_some() {
                eprintln!("crabfarm: esbuild transform executed remotely");
            }
            (outcome, stderr)
        }
        Message::RunLocal { .. } | Message::Error { .. } => return Ok(None),
        _ => return Ok(None),
    };
    let output = match &outcome {
        EsbuildOutcome::Ok {
            output_hash,
            output_size,
        } => {
            anyhow::ensure!(
                *output_size <= MAX_ESBUILD_OUTPUT_BYTES as u64,
                "remote output exceeds limit"
            );
            if *output_size == 0 {
                anyhow::ensure!(
                    *output_hash == BlobHash::of(&[]),
                    "empty remote output hash mismatch"
                );
                Vec::new()
            } else {
                let mut assembler =
                    Assembler::with_budget(&IPC_OUTPUT_BUDGET).with_limit(*output_size);
                loop {
                    let Some(Message::BlobChunk {
                        hash,
                        offset,
                        last,
                        data,
                    }) = conn.recv().await?
                    else {
                        anyhow::bail!("unexpected frame while receiving esbuild output");
                    };
                    if let Some(plain) = assembler.push(&hash, offset, last, &data)? {
                        anyhow::ensure!(
                            hash == *output_hash && plain.len() as u64 == *output_size,
                            "remote output hash or size mismatch"
                        );
                        break plain;
                    }
                }
            }
        }
        EsbuildOutcome::ToolFailed { .. } => Vec::new(),
    };
    Ok(Some((outcome, stderr, output)))
}

fn report(outcome: Outcome, out: &Path) -> i32 {
    match outcome {
        Outcome::Published { bytes, diagnostics } => {
            eprint!("{diagnostics}");
            println!("published {} ({bytes} bytes)", out.display());
            0
        }
        Outcome::ToolFailed { code, diagnostics } => {
            eprint!("{diagnostics}");
            // esbuild's own status; a signal death or an impossible 0 becomes 1.
            code.filter(|c| *c != 0).unwrap_or(1)
        }
    }
}
