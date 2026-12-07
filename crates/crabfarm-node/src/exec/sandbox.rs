//! Sandbox validation, duplicate-job ownership and directory cleanup.

use super::ExecContext;
use crate::guard;
use crate::paths::SandboxMap;
use crate::proto::{Arg, ClientPath, EnvValue, JobId, JobSpec, NodeId};
use anyhow::{Context, bail};
use std::path::{Path, PathBuf};

/// Directory name of a job: 12 hex characters of a hash over the submitter's
/// node id and the job id (CF-9, CF-29). The job id alone is chosen by the
/// submitter, so two submitters (or a malicious one) could otherwise pick the
/// same name and wipe a running job. The name is short because the sandbox
/// path (`<data>/jobs/<name>/r/<client path>`) must stay far below the Windows
/// MAX_PATH even for deep client paths; a collision of two live jobs is caught
/// by `RunningGuard`, which keys on this name.
pub(super) fn job_hex(owner: NodeId, id: &JobId) -> String {
    let mut input = [0u8; 32];
    input[..16].copy_from_slice(&owner.0);
    input[16..].copy_from_slice(&id.0);
    let h = blake3::hash(&input);
    h.as_bytes()[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The jobs directory with symlinks resolved, on Unix. rustc reports the real
/// path of its working directory (macOS temp folders live under the `/var`
/// symlink to `/private/var`), so a remap prefix and the output scan built from
/// the unresolved spelling would match nothing (CF-29). Windows keeps the path as
/// configured: `canonicalize` there yields verbatim `\\?\` forms that differ from what
/// rustc prints.
pub(super) fn real_jobs_dir(jobs_dir: &Path) -> PathBuf {
    if cfg!(unix) {
        let _ = std::fs::create_dir_all(jobs_dir);
        std::fs::canonicalize(jobs_dir).unwrap_or_else(|_| jobs_dir.to_path_buf())
    } else {
        jobs_dir.to_path_buf()
    }
}

/// Jobs running in this process, by `(jobs dir, owner, job id)`: a second
/// request for the same key is refused instead of deleting the first one's
/// sandbox (CF-9).
fn running_jobs() -> &'static std::sync::Mutex<std::collections::HashSet<(PathBuf, String)>> {
    static RUNNING: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashSet<(PathBuf, String)>>,
    > = std::sync::OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

pub(super) struct RunningGuard((PathBuf, String));

impl RunningGuard {
    pub(super) fn claim(ctx: &ExecContext, spec: &JobSpec) -> anyhow::Result<RunningGuard> {
        let key = (ctx.jobs_dir.clone(), job_hex(ctx.owner, &spec.job_id));
        let mut set = running_jobs().lock().unwrap_or_else(|e| e.into_inner());
        if !set.insert(key.clone()) {
            bail!("job is already running on this node");
        }
        Ok(RunningGuard(key))
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        running_jobs()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// Every client path a spec mentions.
pub(super) fn spec_paths(spec: &JobSpec) -> Vec<&ClientPath> {
    let mut v: Vec<&ClientPath> = Vec::new();
    v.extend(spec.inputs.iter().map(|i| &i.path));
    v.extend(spec.dirs.iter());
    v.push(&spec.out_dir);
    v.push(&spec.cwd);
    v.extend(spec.cache_paths.iter().map(|(physical, _)| physical));
    for a in &spec.args {
        match a {
            Arg::Plain(_) => {}
            Arg::Path(p) => v.push(p),
            Arg::PrefixedPath { path, .. } => v.push(path),
            Arg::RemapFrom { from, .. } => v.push(from),
        }
    }
    for (_, e) in &spec.env {
        if let EnvValue::Path(p) = e {
            v.push(p);
        }
    }
    v
}

/// A peer must not be able to place files outside the sandbox with a hand-built
/// path (`..` components, `D:` or `\` inside a component): every path has to be
/// what `ClientPath::parse` yields (which checks each component) and must map
/// below the sandbox root (CF-7).
pub(super) fn validate_paths(spec: &JobSpec, map: &SandboxMap) -> anyhow::Result<()> {
    for p in spec_paths(spec) {
        if ClientPath::parse(p.style, &p.path).as_ref() != Some(p) {
            bail!("job contains a path that is not absolute and normalized");
        }
        sandbox_path(map, p)?;
    }
    Ok(())
}

/// Whether the file system under `jobs_dir` ignores case, so that two sandbox
/// names that differ only in case (or Unicode normalization) are one file
/// (CF-19). Windows and macOS are assumed insensitive (their defaults). Elsewhere
/// the directory is probed once per process (`Aa` created, `aa` looked up); a
/// probe that fails counts as insensitive, which only makes the check stricter.
pub(super) fn sandbox_case_insensitive(jobs_dir: &Path) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        return true;
    }
    static PROBED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PROBED.get_or_init(|| {
        let mut tag = [0u8; 4];
        rand::fill(&mut tag[..]);
        let hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
        let upper = jobs_dir.join(format!(".case-probe-{hex}-Aa"));
        let lower = jobs_dir.join(format!(".case-probe-{hex}-aa"));
        if std::fs::create_dir_all(jobs_dir).is_err() || std::fs::write(&upper, b"").is_err() {
            return true;
        }
        let insensitive = lower.exists();
        let _ = std::fs::remove_file(&upper);
        insensitive
    })
}

/// Refuse a job whose argument list, environment or size is outside what the
/// submitter's wrapper can produce (CF-8). The submitter then runs it locally.
pub fn validate_spec(
    spec: &JobSpec,
    accept_env: &[String],
    accept_build_env: bool,
    peer_host: &str,
    jobs_dir: &Path,
) -> anyhow::Result<()> {
    let node_has = |n: &str| std::env::var_os(n).is_some();
    let policy = guard::Policy {
        peer_host,
        accept_env,
        node_has: &node_has,
        case_insensitive: sandbox_case_insensitive(jobs_dir),
        accept_build_env,
    };
    guard::validate_spec(spec, &policy).map_err(|why| anyhow::anyhow!("job refused: {why}"))
}

/// `SandboxMap::to_sandbox` with an error for a path that cannot be mapped.
pub(super) fn sandbox_path(map: &SandboxMap, p: &ClientPath) -> anyhow::Result<PathBuf> {
    map.to_sandbox(p)
        .context("path cannot be mapped into the sandbox")
}

/// Background removal: first retry after `BASE`, doubling up to `CAP`, at most
/// `ATTEMPTS` tries (about ten minutes with the defaults).
/// Try to remove `dir` until it is gone; `true` when it is. Logs the first
/// failure and the end, never file names inside the directory.
#[cfg(all(test, windows))]
pub(super) fn retry_remove(
    dir: &Path,
    attempts: u32,
    base: std::time::Duration,
    cap: std::time::Duration,
) -> bool {
    let mut delay = base;
    for attempt in 0..attempts {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => {
                if attempt > 0 {
                    tracing::info!(
                        "job directory {} removed after {attempt} retries",
                        dir.display()
                    );
                }
                return true;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(e) => {
                if attempt == 0 {
                    tracing::warn!(
                        "could not delete job directory {} yet: {e}; retrying in the background",
                        dir.display()
                    );
                }
            }
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(cap);
    }
    let gone = std::fs::remove_dir_all(dir).is_ok() || !dir.exists();
    if !gone {
        tracing::error!(
            "job directory {} still exists after {attempts} attempts; it holds job sources and must be deleted by hand",
            dir.display()
        );
    }
    gone
}

/// Deletes the job directory when dropped. The normal path calls
/// `remove_job_dir` explicitly; this covers a dropped future.
pub(super) struct DirGuard<'a>(
    pub(super) PathBuf,
    pub(super) &'a crate::cleanup::Cleanup,
    pub(super) bool,
);

impl Drop for DirGuard<'_> {
    fn drop(&mut self) {
        if !self.2 {
            return;
        }
        match std::fs::remove_dir_all(&self.0) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => self.1.request(self.0.clone()),
        }
    }
}

/// Remove the job directory, retrying briefly: on Windows a file stays locked
/// for a moment after its process exited (virus scanner, handle teardown).
/// Whatever is still there after that goes to the background cleanup.
pub(super) async fn remove_job_dir(dir: &Path, cleanup: &crate::cleanup::Cleanup) {
    for _ in 0..10 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
        }
    }
    cleanup.request(dir.to_path_buf());
}

/// Delete everything below `<data>/jobs`: sandboxes a crashed node left
/// behind. Directories that cannot be removed yet are retried in the
/// background. Call at node start, before any job runs.
pub fn sweep_jobs(jobs_dir: &Path) {
    if let Ok(cleanup) = crate::cleanup::Cleanup::new() {
        sweep_jobs_with_cleanup(jobs_dir, &cleanup);
    }
}

pub fn sweep_jobs_with_cleanup(jobs_dir: &Path, cleanup: &crate::cleanup::Cleanup) {
    let Ok(rd) = std::fs::read_dir(jobs_dir) else {
        return;
    };
    for e in rd.flatten() {
        let path = e.path();
        let removed = if e.file_type().is_ok_and(|t| t.is_dir()) {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if removed.is_err() && path.exists() {
            cleanup.request(path);
        }
    }
}
