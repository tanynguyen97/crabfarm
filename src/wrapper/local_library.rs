//! Record a supported incremental library while keeping the compiler local.

use super::{close_ipc, local_command_with_policy, repository};
use crate::proto::{ClientPath, JobId, Message};
use crate::rustc_args::{self, ClassifyOptions};
use crate::transport::FramedConn;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

const NOTICE_WAIT: Duration = Duration::from_secs(2);

pub(super) fn track(
    rustc: &str,
    args: &[String],
    expanded: &[String],
    opts: &ClassifyOptions<'_>,
    cfg: &crate::config::Config,
    data_dir: &Path,
) -> Option<i32> {
    let plan = rustc_args::incremental_library(expanded, opts)?;
    track_plan(rustc, args, expanded, opts, cfg, data_dir, plan)
}

pub(super) fn track_plan(
    rustc: &str,
    args: &[String],
    expanded: &[String],
    opts: &ClassifyOptions<'_>,
    cfg: &crate::config::Config,
    data_dir: &Path,
    plan: rustc_args::RemoteCandidate,
) -> Option<i32> {
    let out = std::env::var("OUT_DIR").ok();
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR")
        .and_then(|path| ClientPath::from_local(Path::new(&path), opts.cwd));
    if rustc_args::is_build_script_probe(&plan, out.as_deref())
        || cfg.local_only.iter().chain(&cfg.sensitive).any(|prefix| {
            ClientPath::parse(opts.style, prefix).is_some_and(|prefix| {
                plan.input.starts_with(&prefix)
                    || manifest
                        .as_ref()
                        .is_some_and(|path| path.starts_with(&prefix))
            })
        })
    {
        return None;
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let mut conn = rt.block_on(crate::ipc::connect(data_dir)).ok()?;
    let job_id = JobId(rand::random());
    rt.block_on(async {
        tokio::time::timeout(
            NOTICE_WAIT,
            conn.send(&Message::TrackLocalLibrary {
                job_id,
                crate_name: plan.crate_name,
                produces: plan.produces.clone(),
                externs: plan.externs,
                repo_name: repository::activity_name(opts.cwd, repository::out_dir_arg(expanded)),
            }),
        )
        .await
    })
    .ok()?
    .ok()?;
    loop {
        match rt.block_on(crate::ipc::recv_outcome(
            &mut conn,
            crate::ipc::NODE_SILENCE_LIMIT,
        )) {
            crate::ipc::Recv::Frame(frame) => match *frame {
                Message::Keepalive => continue,
                Message::RunLocal { .. } => break,
                _ => {
                    rt.block_on(close_ipc(conn));
                    return None;
                }
            },
            crate::ipc::Recv::TimedOut => {
                crate::ipc::mark_unresponsive(data_dir);
                rt.block_on(close_ipc(conn));
                return None;
            }
            crate::ipc::Recv::Closed => {
                rt.block_on(close_ipc(conn));
                return None;
            }
        }
    }

    // The actual invocation and its inner wrapper are unchanged. Intercept
    // stderr only so Cargo receives each artifact notice after the graph check.
    let mut conn = Some(conn);
    let code = match local_command_with_policy(rustc, args, None)
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(mut child) => {
            if let Some(stderr) = child.stderr.take() {
                let mut expected = plan.produces;
                let mut input = BufReader::new(stderr);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match input.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    if let Some(link) = conn.as_mut()
                        && let Ok(text) = std::str::from_utf8(&buf)
                        && let Some((file, kind)) =
                            crate::rewrite::artifact(text.trim_end_matches(['\r', '\n']))
                        && (kind == "metadata" || kind == "link")
                        && let Some(path) = ClientPath::from_local(Path::new(&file), opts.cwd)
                        && let Some(i) = expected.iter().position(|p| p == &path)
                    {
                        let path = expected.swap_remove(i);
                        if let Err(reason) = rt.block_on(report_artifact(link, path)) {
                            if std::env::var_os("CRABFARM_LOG").is_some() {
                                eprintln!("crabfarm: local library tracking stopped: {reason}");
                            }
                            // Don't reuse a connection after a partial frame or timeout.
                            conn.take();
                        }
                    }
                    let _ = std::io::stderr().lock().write_all(&buf);
                }
            }
            child
                .wait()
                .ok()
                .and_then(|status| status.code())
                .unwrap_or(1)
        }
        Err(e) => {
            eprintln!("crabfarm: could not run {rustc}: {e}");
            1
        }
    };
    if let Some(mut conn) = conn {
        let _ = rt.block_on(async {
            tokio::time::timeout(
                NOTICE_WAIT,
                conn.send(&Message::LocalDone {
                    code,
                    produces: Vec::new(),
                    capture: None,
                }),
            )
            .await
        });
        rt.block_on(close_ipc(conn));
    }
    Some(code)
}

async fn report_artifact<S>(link: &mut FramedConn<S>, path: ClientPath) -> Result<(), &'static str>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    tokio::time::timeout(NOTICE_WAIT, link.send(&Message::LocalArtifact { path }))
        .await
        .map_err(|_| "timed out sending artifact notice")?
        .map_err(|_| "could not send artifact notice")?;

    // Unlike the send, this waits for the node to read and hash a file. Give
    // verification the normal node silence budget, not the IPC write budget.
    // A keepalive queued before RunLocal isn't an artifact acknowledgement.
    tokio::time::timeout(crate::ipc::NODE_SILENCE_LIMIT, async {
        loop {
            match link.recv().await {
                Ok(Some(Message::LocalArtifactChecked)) => return Ok(()),
                Ok(Some(Message::Keepalive)) => continue,
                Ok(Some(_)) => return Err("unexpected reply to artifact notice"),
                Ok(None) | Err(_) => return Err("node connection lost during artifact check"),
            }
        }
    })
    .await
    .map_err(|_| "timed out waiting for artifact check")?
}

#[cfg(test)]
mod tests;
