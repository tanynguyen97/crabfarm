//! Authenticated wrapper job exchange and cache/local-fallback coordination.

use super::capture::{notice_key, run_local_capturing_with_policy, write_line};
use super::environment::{blocked_env, forwarded_env, learn_env_deps, missing_env_deps};
use super::environment::{build_env_names_from_out_dir, dep_info_file};
use super::{passthrough, publication::Publication};
use crate::config::Config;
use crate::ipc;
use crate::proto::{ClientPath, JobId, JobSpec, LocalReason, Message, ToolchainId};
use crate::rewrite;
use crate::rustc_args::RemoteCandidate;
use std::collections::HashSet;
use std::path::Path;

// ------------------------------------------------------------------ submit

/// How the remote run ended, from the wrapper's point of view.
pub(super) enum Verdict {
    /// Finished; exit with this code.
    Exit(i32),
    /// Run rustc here (nothing of the remote diagnostics was printed).
    Local { reason: Option<LocalReason> },
}

#[allow(clippy::too_many_arguments)]
pub(super) fn submit(
    rustc: &str,
    args: &[String],
    cand: RemoteCandidate,
    tc: ToolchainId,
    cfg: &Config,
    data_dir: &Path,
    cwd: &Path,
    expanded: &[String],
) -> i32 {
    let link_profile = if cand.links_executable {
        let profile = crabfarm_compiler::msvc_linking::discover(Path::new(rustc));
        let Ok(profile) = profile else {
            return super::adaptive_passthrough(rustc, args, LocalReason::Linking);
        };
        if !cand.args.iter().any(|arg| {
            matches!(arg, crate::proto::Arg::PrefixedPath { prefix, path }
            if prefix.ends_with("linker=") && profile.matches_linker(&path.path))
        }) {
            return super::adaptive_passthrough(rustc, args, LocalReason::Linking);
        }
        Some(profile.fingerprint)
    } else {
        None
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return passthrough(rustc, args);
    };
    let Ok(mut conn) = rt.block_on(ipc::connect(data_dir)) else {
        return passthrough(rustc, args);
    };
    let Some(cwd_client) = ClientPath::from_local(cwd, cwd) else {
        return passthrough(rustc, args);
    };

    // Only what cargo sets for rustc and what the user listed travels (CF-18).
    // Names recorded from an earlier local build of this crate are NOT added.
    //
    // Names the crate's own build script emitted as `rustc-env` (CF-21) travel
    // too, found in the output cargo wrote locally for this package.
    let build_names = match std::env::var_os("OUT_DIR") {
        Some(out_dir) => {
            let names = build_env_names_from_out_dir(Path::new(&out_dir));
            if names.is_none() && std::env::var_os("CRABFARM_LOG").is_some() {
                // Not guessed: a missing name makes the remote compile fail and
                // the local rerun (DESIGN section 10) builds the crate.
                eprintln!(
                    "crabfarm: stat build_script_output_missing {}",
                    cand.crate_name
                );
            }
            names.unwrap_or_default()
        }
        None => Vec::new(),
    };
    let mut allowed = cfg.forward_env.clone();
    allowed.extend(build_names.iter().cloned());
    let env = forwarded_env(std::env::vars(), &allowed);
    let forwarded: HashSet<String> = env
        .iter()
        .map(|(k, _)| crate::guard::env_name_key(k).into_owned())
        .collect();
    // A variable this crate was seen to read (from a `.d` file the local rustc
    // wrote) that is set now but would not reach the peer: build locally.
    let force_local = !blocked_env(data_dir, &cand.crate_name, &forwarded, |n| {
        std::env::var_os(n).is_some()
    })
    .is_empty();
    // Names beyond DESIGN section 9; the executor accepts only these. A name the
    // build script declared is `build_env` (source-stamped), everything else
    // beyond the allow-list came from `forward_env`.
    let is_build = |k: &str| build_names.iter().any(|b| crate::guard::env_name_eq(b, k));
    let beyond: Vec<String> = env
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| !crate::guard::design_env(k))
        .collect();
    let build_env: Vec<String> = beyond.iter().filter(|k| is_build(k)).cloned().collect();
    let extra_env: Vec<String> = beyond.into_iter().filter(|k| !is_build(k)).collect();
    let local_policy = cfg
        .cache_worktrees
        .then(|| {
            crabfarm_compiler::cache_paths::invocation_policy(expanded, &tc, &cwd_client, &env)
        })
        .flatten();
    let cache_paths = local_policy
        .as_ref()
        .map(|(_, roots)| roots.clone())
        .unwrap_or_default();
    // The stripped request is safe to send, but its key cannot describe a local
    // run with incremental enabled, and should never be reused in its place.
    let stripped_incremental = cfg.remote_incremental == crate::config::RemoteIncremental::Strip
        && crabfarm_compiler::rustc_args::has_incremental(expanded);
    // A job that stays local carries no environment at all.
    let (env, extra_env, build_env) = if force_local {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        (env, extra_env, build_env)
    };
    let spec = JobSpec {
        job_id: JobId({
            let mut b = [0u8; 16];
            rand::fill(&mut b[..]);
            b
        }),
        toolchain: tc,
        target: cand.target.clone(),
        args: cand.args.clone(),
        cwd: cwd_client,
        extra_env,
        build_env,
        env,
        inputs: Vec::new(),
        dirs: Vec::new(),
        out_dir: cand.out_dir.clone(),
        crate_name: cand.crate_name.clone(),
        no_retain: stripped_incremental || cand.links_executable,
        needs_host: cand.is_proc_macro || cand.links_executable,
        cache_paths,
        shared_cache: false,
        link_profile,
    };
    let submit = Message::Submit {
        spec,
        rustc: rustc.to_string(),
        produces: cand.produces.clone(),
        outputs: cand.artifacts.required.clone(),
        externs: cand.externs.clone(),
        input: cand.input.clone(),
        search_dirs: cand.search_dirs.clone(),
        link_libs: cand.link_libs.clone(),
        force_local,
        repo_name: super::repository::activity_name(cwd, Some(&cand.out_dir.to_local())),
    };
    if let Some(value) = std::env::var_os("CRABFARM_COORDINATOR_BUILD") {
        let Some(id) = value.to_str().and_then(|s| s.parse().ok()) else {
            return passthrough(rustc, args);
        };
        if rt
            .block_on(conn.send(&Message::CoordinatorSubmit { id }))
            .is_err()
        {
            return passthrough(rustc, args);
        }
    }
    if rt.block_on(conn.send(&submit)).is_err() {
        return passthrough(rustc, args);
    }

    let dep_file = dep_info_file(&cand).expect("submitted artifact plan requires dep-info");
    let mut publication = Publication::new(&cand);
    // Diagnostics of every crate stay buffered until the remote result is known
    // (CF-21): any remote failure is judged by a local run, registry crates
    // included (they compile with `--cap-lints allow`, so little is buffered).
    let mut buffered: Vec<(bool, String)> = Vec::new();
    let mut diagnostics = crabfarm_compiler::artifacts::DiagnosticBudget::default();
    let mut retry_pending = false;
    // Artifact notices cargo has already seen for this job (CF-16): a local
    // rerun rewrites the files but must not announce them a second time.
    let mut relayed_notices: HashSet<(String, String)> = HashSet::new();
    let mut dep_verified = false;
    let mut holding_notices = false;

    let verdict = loop {
        // The node sends a keepalive every few seconds while it works; silence
        // means it is hung or gone (CF-19): the farm side failed, build here.
        // Only a real silence timeout writes `node-unresponsive` (CF-44): a
        // dropped connection falls back for this crate without making every
        // other wrapper bypass the node and depgraph.
        let msg = match rt.block_on(ipc::recv_outcome(&mut conn, ipc::NODE_SILENCE_LIMIT)) {
            ipc::Recv::Frame(m) => *m,
            ipc::Recv::TimedOut => {
                ipc::mark_unresponsive(data_dir);
                break Verdict::Local { reason: None };
            }
            ipc::Recv::Closed => {
                break Verdict::Local { reason: None };
            }
        };
        // Frames already queued for the rejected attempt (including Exit)
        // cannot become authoritative while the node arranges local admission.
        if retry_pending && !matches!(msg, Message::RunLocal { .. } | Message::Error { .. }) {
            continue;
        }
        if let Message::Stderr { line } | Message::Stdout { line } = &msg
            && diagnostics.admit(line.len()).is_err()
        {
            buffered.clear();
            if rt
                .block_on(conn.send(&Message::RetryLocal {
                    reason: LocalReason::RemoteFailed,
                }))
                .is_ok()
            {
                retry_pending = true;
                diagnostics = Default::default();
                continue;
            }
            break Verdict::Local { reason: None };
        }
        match msg {
            Message::Keepalive => {}
            Message::RunLocal { reason } => {
                break Verdict::Local {
                    reason: Some(reason),
                };
            }
            Message::PublishOutput {
                path,
                staged,
                early,
            } => {
                let accepted = publication.publish(&path, &staged).is_ok();
                if !accepted {
                    buffered.clear();
                    if rt
                        .block_on(conn.send(&Message::RetryLocal {
                            reason: LocalReason::RemoteFailed,
                        }))
                        .is_err()
                    {
                        break Verdict::Local { reason: None };
                    }
                    retry_pending = true;
                    continue;
                }
                if early && rt.block_on(conn.send(&Message::OutputPublished)).is_err() {
                    break Verdict::Local { reason: None };
                }
            }
            Message::Stderr { line } => match rewrite::artifact(&line) {
                Some((file, emit)) if crabfarm_compiler::artifacts::is_early_emit(&emit) => {
                    if emit == "dep-info" && publication.contains_dep_info() {
                        dep_verified = dep_info_verified(&dep_file, &forwarded);
                    }
                    // A notice cannot release Cargo dependents until this attempt
                    // supplies the dep-info that establishes environment coverage.
                    if !holding_notices && dep_verified && publication.contains_notice(&file) {
                        relayed_notices.insert(notice_key(&file, &emit));
                        write_line(false, &line);
                    } else {
                        holding_notices = true;
                        buffered.push((false, line));
                    }
                }
                _ => buffered.push((false, line)),
            },
            Message::Stdout { line } => buffered.push((true, line)),
            Message::Exit { code } => {
                if code != 0 {
                    // A crate may fail remotely for reasons that are not real
                    // (inputs outside the package directory, an environment
                    // variable that did not travel): judge it by a local run,
                    // for registry and path crates alike (DESIGN section 10).
                    buffered.clear();
                    if rt
                        .block_on(conn.send(&Message::RetryLocal {
                            reason: LocalReason::RemoteCompileErrorRetry,
                        }))
                        .is_err()
                    {
                        break Verdict::Local { reason: None };
                    }
                    retry_pending = true;
                    continue;
                }
                if !publication.complete() || !dep_info_verified(&dep_file, &forwarded) {
                    buffered.clear();
                    if rt
                        .block_on(conn.send(&Message::RetryLocal {
                            reason: LocalReason::EnvDependency,
                        }))
                        .is_err()
                    {
                        break Verdict::Local { reason: None };
                    }
                    retry_pending = true;
                    continue;
                }
                // An acknowledgement failure does not invalidate the already
                // published artifacts; the node will conservatively skip recording.
                let _ = rt.block_on(async {
                    tokio::time::timeout(
                        std::time::Duration::from_secs(1),
                        conn.send(&Message::ResultAccepted),
                    )
                    .await
                });
                for (out, line) in buffered.drain(..) {
                    write_line(out, &line);
                }
                break Verdict::Exit(code);
            }
            // The node refused this wrapper (another protocol version): the
            // build goes on without it. Said only when logging is on, since
            // every crate of the build would repeat it.
            Message::Error { message } => {
                if std::env::var_os("CRABFARM_LOG").is_some() {
                    eprintln!("crabfarm: {message}");
                }
                break Verdict::Local { reason: None };
            }
            // A node that answers with anything else is not one to rely on.
            _ => {
                break Verdict::Local { reason: None };
            }
        }
    };

    match verdict {
        Verdict::Exit(code) => {
            rt.block_on(close_ipc(conn));
            code
        }
        Verdict::Local { reason } => {
            // The dep-info at this path may be the peer's (the submitter moves
            // it into place early): remove it, so that what is read after the
            // run was certainly written by the local rustc.
            let _ = std::fs::remove_file(&dep_file);
            // No `RunLocal`: the node did not hand over a slot, so it is silent,
            // hung or gone. Close the connection BEFORE rustc starts (CF-25):
            // a node that was only stalled and resumes sees the closed
            // connection and writes no remote output onto the files this local
            // rustc is about to write.
            let conn = if reason.is_some() {
                Some(conn)
            } else {
                rt.block_on(close_ipc(conn));
                None
            };
            let (code, printed) =
                run_local_capturing_with_policy(rustc, args, &relayed_notices, local_policy);
            // The compile cache (DESIGN section 16) may keep this run only when
            // it read nothing the cache key does not cover: no variable the
            // dep-info lists was set here without being part of the job.
            let mut cacheable = false;
            if code == 0 {
                cacheable = learn_env_deps(data_dir, &cand.crate_name, &dep_file, &forwarded);
            }
            if let Some(mut conn) = conn {
                // Releases the local slot the node reserved for this run.
                let _ = rt.block_on(conn.send(&Message::LocalDone {
                    code,
                    produces: cand.produces.clone(),
                    capture: (cacheable && cfg.cache).then_some(printed).flatten(),
                }));
                // Clean FIN so Windows does not reset the socket and lose
                // `LocalDone` (CF-44, CF-39).
                rt.block_on(close_ipc(conn));
            }
            code
        }
    }
}

/// Shut the IPC connection down cleanly and drain any unread peer bytes before
/// dropping, so Windows does not turn the close into a TCP RST that discards
/// our last frame (`LocalDone`, CF-39, CF-44). Bounded to 1 s and 64 KiB.
pub(super) async fn close_ipc(mut conn: crate::transport::FramedConn<tokio::net::TcpStream>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), conn.stream.shutdown()).await;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), async {
        let mut buf = [0u8; 4096];
        let mut left = 64 * 1024usize;
        while left > 0 {
            match conn.stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => left = left.saturating_sub(n),
            }
        }
    })
    .await;
    drop(conn);
}

fn dep_info_verified(path: &Path, forwarded: &HashSet<String>) -> bool {
    const MAX_DEP_INFO: u64 = 16 * 1024 * 1024;
    crate::ccache::read_capped(path, MAX_DEP_INFO)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|text| {
            !crate::ccache::dep_files(&text).is_empty()
                && missing_env_deps(&text, forwarded, |name| std::env::var_os(name).is_some())
                    .is_empty()
        })
}
