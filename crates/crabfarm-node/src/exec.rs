//! Package C. Run one job on the executing peer (DESIGN section 9).
//!
//! Transport-agnostic: the caller (node, package D) moves frames; this module
//! materializes the sandbox, runs rustc under the node jobserver, and emits
//! [`ExecEvent`]s in the order the submitter must apply them.

use crate::cas::BlobStore;
use crate::guard;
use crate::paths::{SandboxMap, host_style};
use crate::proto::{Arg, BlobHash, ClientPath, EnvValue, JobId, JobSpec, NodeId};
use crate::rewrite::{self, Rewriter};
use crate::rustc_args::render_args;
use crate::toolchain::Installed;
use anyhow::{Context, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::sync::mpsc;

/// Node-wide jobserver shared by all rustc processes on this peer.
pub struct NodeJobserver {
    pub client: jobserver::Client,
}

impl NodeJobserver {
    pub fn new(slots: u32) -> anyhow::Result<NodeJobserver> {
        let client = jobserver::Client::new(slots.max(1) as usize).context("create jobserver")?;
        Ok(NodeJobserver { client })
    }
}

/// Events for the submitter, in order.
#[derive(Debug)]
pub enum ExecEvent {
    Started,
    /// Already rewritten to client paths.
    Stderr(String),
    Stdout(String),
    /// A produced file: the plaintext is stored in the blob store under the
    /// submitter's key (unless `spec.no_retain`) and also returned here.
    /// `.d` files are already rewritten. For an artifact notification line
    /// the `Output` is emitted BEFORE the corresponding `Stderr` line.
    Output {
        path: ClientPath,
        hash: BlobHash,
        data: Vec<u8>,
    },
    /// The output `path` contains this peer's sandbox path (CF-10). Sent once,
    /// instead of that output; the job is stopped right after and no `Exit` follows.
    Tainted(ClientPath),
    Exit(i32),
}

/// Why `run` ended without an `Exit` event. Carried inside the `anyhow` error
/// so the node can tell a deadline or a cancel from an infrastructure failure
/// (`err.downcast_ref::<ExecAborted>()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ExecAborted {
    #[error("job timed out")]
    Timeout,
    #[error("job cancelled")]
    Cancelled,
    /// An output embeds the sandbox path; `ExecEvent::Tainted` was sent.
    #[error("output embeds the sandbox path")]
    Tainted,
}

pub struct ExecContext<'a> {
    pub cleanup: &'a crate::cleanup::Cleanup,
    /// `<data>/jobs`
    pub jobs_dir: PathBuf,
    pub store: &'a BlobStore,
    pub jobserver: &'a NodeJobserver,
    /// Submitter node id and blob key (for reading inputs and storing outputs).
    pub owner: NodeId,
    pub key: [u8; 32],
    pub timeout: std::time::Duration,
    /// Config `accept_env` of this node (CF-19).
    pub accept_env: &'a [String],
    /// Config `accept_build_env` of this node (CF-25).
    pub accept_build_env: bool,
}

/// Inputs from `spec.inputs` that are not in the store for `owner`.
pub fn missing_inputs(ctx: &ExecContext, spec: &JobSpec) -> Vec<BlobHash> {
    let mut seen = std::collections::HashSet::new();
    spec.inputs
        .iter()
        .filter(|i| !ctx.store.has(ctx.owner, &i.hash))
        .filter(|i| seen.insert(i.hash))
        .map(|i| i.hash)
        .collect()
}

/// Directory name of a job: 12 hex characters of a hash over the submitter's
/// node id and the job id (CF-9, CF-29). The job id alone is chosen by the
/// submitter, so two submitters (or a malicious one) could otherwise pick the
/// same name and wipe a running job. The name is short because the sandbox
/// path (`<data>/jobs/<name>/r/<client path>`) must stay far below the Windows
/// MAX_PATH even for deep client paths; a collision of two live jobs is caught
/// by `RunningGuard`, which keys on this name.
fn job_hex(owner: NodeId, id: &JobId) -> String {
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
fn real_jobs_dir(jobs_dir: &Path) -> PathBuf {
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

struct RunningGuard((PathBuf, String));

impl RunningGuard {
    fn claim(ctx: &ExecContext, spec: &JobSpec) -> anyhow::Result<RunningGuard> {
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

/// Build-related variables the node must not leak into a job: the job gets
/// its own only from the submitter (`spec.env`). System variables (PATH,
/// SystemRoot, LIB, INCLUDE, ...) stay because rustc and the MSVC linker need them.
fn is_build_var(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.starts_with("CARGO")
        || n.starts_with("RUSTC")
        || n.starts_with("RUSTDOC")
        || n.starts_with("DEP_")
        || crate::guard::APPLE_DEPLOYMENT_VARS.contains(&n.as_str())
        || matches!(
            n.as_str(),
            "RUSTFLAGS"
                | "OUT_DIR"
                | "TARGET"
                | "HOST"
                | "PROFILE"
                | "NUM_JOBS"
                | "OPT_LEVEL"
                | "DEBUG"
                | "MAKEFLAGS"
                | "MFLAGS"
        )
}

/// Every client path a spec mentions.
fn spec_paths(spec: &JobSpec) -> Vec<&ClientPath> {
    let mut v: Vec<&ClientPath> = Vec::new();
    v.extend(spec.inputs.iter().map(|i| &i.path));
    v.extend(spec.dirs.iter());
    v.push(&spec.out_dir);
    v.push(&spec.cwd);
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
fn validate_paths(spec: &JobSpec, map: &SandboxMap) -> anyhow::Result<()> {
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
fn sandbox_case_insensitive(jobs_dir: &Path) -> bool {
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
fn sandbox_path(map: &SandboxMap, p: &ClientPath) -> anyhow::Result<PathBuf> {
    map.to_sandbox(p)
        .context("path cannot be mapped into the sandbox")
}

/// Background removal: first retry after `BASE`, doubling up to `CAP`, at most
/// `ATTEMPTS` tries (about ten minutes with the defaults).
/// Try to remove `dir` until it is gone; `true` when it is. Logs the first
/// failure and the end, never file names inside the directory.
#[cfg(test)]
fn retry_remove(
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
struct DirGuard<'a>(PathBuf, &'a crate::cleanup::Cleanup, bool);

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
async fn remove_job_dir(dir: &Path, cleanup: &crate::cleanup::Cleanup) {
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

/// Linker programs a job may name by absolute path (the submitter's own
/// toolchain layout); anything else is dropped.
fn known_linker(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "link"
            | "lld-link"
            | "rust-lld"
            | "ld"
            | "ld.lld"
            | "lld"
            | "cc"
            | "gcc"
            | "g++"
            | "c++"
            | "clang"
            | "clang++"
    ) || ["-gcc", "-g++", "-clang", "-cc"]
        .iter()
        .any(|s| stem.ends_with(s))
}

fn under_dir(p: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('\\', "/")
    };
    norm(p).starts_with(&norm(dir))
}

/// The submitter's `-C linker=<absolute path>` names a file of ITS machine.
/// Keep it (as that native path, not a sandbox path) only when this peer has
/// the same host triple and a known linker program at exactly that path,
/// outside the job sandboxes; otherwise drop the flag and let rustc use its
/// default linker (rustc_args docs, DESIGN section 5).
fn linker_on_this_peer(
    spec: &JobSpec,
    toolchain: &Installed,
    jobs_dir: &Path,
    p: &ClientPath,
) -> Option<String> {
    if spec.toolchain.host != toolchain.id.host || p.style != host_style() {
        return None;
    }
    let native = Path::new(&p.path);
    (native.is_file() && known_linker(native) && !under_dir(native, jobs_dir))
        .then(|| p.path.clone())
}

/// `render_args` with the sandbox mapping, except for `-C linker=<path>`.
fn render_job_args(
    spec: &JobSpec,
    map: &SandboxMap,
    toolchain: &Installed,
    jobs_dir: &Path,
) -> Vec<String> {
    let args = &spec.args;
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        match (&args[i], args.get(i + 1)) {
            // `-C linker=<path>`: flag and value are separate arguments.
            (Arg::Plain(flag), Some(Arg::PrefixedPath { prefix, path }))
                if (flag == "-C" || flag == "--codegen") && prefix == "linker=" =>
            {
                match linker_on_this_peer(spec, toolchain, jobs_dir, path) {
                    Some(native) => {
                        out.push(flag.clone());
                        out.push(format!("linker={native}"));
                    }
                    None => {
                        tracing::debug!(
                            crate_name = crate::proto::log_safe(&spec.crate_name).as_str(),
                            "dropped -C linker"
                        )
                    }
                }
                i += 2;
            }
            (Arg::PrefixedPath { prefix, path }, _) if prefix.ends_with("linker=") => {
                match linker_on_this_peer(spec, toolchain, jobs_dir, path) {
                    Some(native) => out.push(format!("{prefix}{native}")),
                    None => {
                        tracing::debug!(
                            crate_name = crate::proto::log_safe(&spec.crate_name).as_str(),
                            "dropped -C linker"
                        )
                    }
                }
                i += 1;
            }
            (a, _) => {
                out.extend(render_args(std::slice::from_ref(a), &|p| map.render(p)));
                i += 1;
            }
        }
    }
    out
}

enum Line {
    Out(String),
    Err(String),
    Oversized,
}

fn spawn_reader<R: AsyncRead + Unpin + Send + 'static>(
    r: R,
    tx: mpsc::Sender<Line>,
    is_err: bool,
) -> tokio::task::JoinHandle<()> {
    // Own task per pipe: `read_until` is not cancel safe inside `select!`.
    tokio::spawn(async move {
        let mut br = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let limit = crabfarm_compiler::artifacts::MAX_DIAGNOSTIC_LINE;
            let mut bounded = (&mut br).take(limit as u64 + 1);
            match bounded.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if buf.len() > limit {
                        let _ = tx.send(Line::Oversized).await;
                        return;
                    }
                    while matches!(buf.last(), Some(b'\n' | b'\r')) {
                        buf.pop();
                    }
                    let s = String::from_utf8_lossy(&buf).into_owned();
                    let line = if is_err { Line::Err(s) } else { Line::Out(s) };
                    if tx.send(line).await.is_err() {
                        break;
                    }
                }
            }
        }
    })
}

/// The strings under which this job's sandbox root can appear inside an output:
/// the host spelling, the other separator spelling and the `\\?\` prefixed forms
/// (CF-10). UTF-16 is not searched: rustc writes UTF-8.
fn sandbox_needles(map: &SandboxMap) -> Vec<Vec<u8>> {
    let host = map.root.to_string_lossy().into_owned();
    let host = if cfg!(windows) {
        host.replace('/', "\\")
    } else {
        host
    };
    let other = if host.contains('\\') {
        host.replace('\\', "/")
    } else {
        host.replace('/', "\\")
    };
    let mut v = vec![host.clone(), other.clone()];
    if cfg!(windows) {
        v.push(format!(r"\\?\{host}"));
        v.push(format!("//?/{other}"));
    }
    v.sort();
    v.dedup();
    v.into_iter().map(String::into_bytes).collect()
}

/// A macOS dynamic library records the path it was linked to as its own
/// install name, which would be the sandbox path (CF-29). Nothing resolves a
/// proc-macro through its install name (rustc loads it by path), so the name is
/// set to a neutral `@rpath/<file>`; without it every proc macro built on a Mac
/// peer would be rejected by the sandbox-path scan and rebuilt locally.
fn dylib_install_name_args(spec: &JobSpec) -> Vec<String> {
    if !spec.target.contains("apple-darwin") {
        return Vec::new();
    }
    let plain: Vec<&str> = spec
        .args
        .iter()
        .filter_map(|a| match a {
            Arg::Plain(s) => Some(s.as_str()),
            _ => None,
        })
        .collect();
    // The value of `--flag value` / `--flag=value` (and `-C key=value`).
    let value = |flag: &str, key: Option<&str>| -> Option<&str> {
        plain.iter().enumerate().find_map(|(i, s)| {
            if let Some(v) = s.strip_prefix(&format!("{flag}=")) {
                return Some(v);
            }
            if *s == flag {
                let next = *plain.get(i + 1)?;
                return match key {
                    Some(k) => next.strip_prefix(&format!("{k}=")),
                    None => Some(next),
                };
            }
            None
        })
    };
    let crate_type = value("--crate-type", None);
    // The guard only lets `lib`, `rlib` and `proc-macro` through, so this only
    // ever fires for proc-macros.
    if crate_type != Some("proc-macro") {
        return Vec::new();
    }
    let name = value("--crate-name", None).unwrap_or(&spec.crate_name);
    let extra = plain
        .iter()
        .find_map(|s| s.strip_prefix("extra-filename="))
        .unwrap_or("");
    // Both parts are spliced into one `-Wl,` argument, where a comma would start
    // another linker argument: allow only the characters cargo itself uses
    // (crate names and `-<hash>` suffixes) and otherwise add nothing (the
    // install name is then the sandbox path, which the output scan catches).
    let safe = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    if name.is_empty() || !safe(name) || !safe(extra) {
        return Vec::new();
    }
    vec![
        "-C".into(),
        format!("link-arg=-Wl,-install_name,@rpath/lib{name}{extra}.dylib"),
    ]
}

/// Debug-symbol files list the object and output paths of the link by design
/// (a proc-macro `.pdb` always names the sandbox), and so does the export file
/// `link.exe` leaves next to a proc-macro DLL (`.dll.exp`, CF-29). Nothing loads
/// them at build or run time, so they are the kinds of output the scan skips.
fn scan_exempt(path: &ClientPath) -> bool {
    path.path
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdb") || ext.eq_ignore_ascii_case("exp"))
}

fn contains_bytes(hay: &[u8], needle: &[u8]) -> bool {
    let Some(last_start) = hay.len().checked_sub(needle.len()) else {
        return false;
    };
    let Some(&first) = needle.first() else {
        return false;
    };
    let mut i = 0;
    while i <= last_start {
        match hay[i..=last_start].iter().position(|b| *b == first) {
            Some(off) if hay[i + off..i + off + needle.len()] == *needle => return true,
            Some(off) => i += off + 1,
            None => return false,
        }
    }
    false
}

/// Sends events and remembers what was already emitted as an output.
struct Emitter<'a> {
    diagnostics: crabfarm_compiler::artifacts::DiagnosticBudget,
    output_bytes: u64,
    cancel: &'a tokio_util::sync::CancellationToken,
    deadline: tokio::time::Instant,
    ctx: &'a ExecContext<'a>,
    spec: &'a JobSpec,
    map: &'a SandboxMap,
    rewriter: &'a Rewriter,
    events: &'a mpsc::Sender<ExecEvent>,
    /// Outputs already sent (hash of what was sent).
    emitted: HashMap<ClientPath, BlobHash>,
    needles: Vec<Vec<u8>>,
    /// Output blobs stored for the owner so far (dropped again when tainted).
    stored: Vec<BlobHash>,
}

impl Emitter<'_> {
    async fn send(&self, ev: ExecEvent) -> anyhow::Result<()> {
        // The receiver is gone: nobody wants this job any more.
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(anyhow::Error::from(ExecAborted::Cancelled)),
            _ = tokio::time::sleep_until(self.deadline) => Err(anyhow::Error::from(ExecAborted::Timeout)),
            result = self.events.send(ev) => result.map_err(|_| anyhow::Error::from(ExecAborted::Cancelled)),
        }
    }

    /// Send one produced file (rewriting `.d` files) and store it.
    async fn output(&mut self, path: ClientPath, mut data: Vec<u8>) -> anyhow::Result<()> {
        self.output_bytes = self.output_bytes.saturating_add(data.len() as u64);
        anyhow::ensure!(
            self.output_bytes <= crabfarm_compiler::artifacts::MAX_OUTPUT_BYTES,
            "job outputs exceed budget"
        );
        if path.path.ends_with(".d") {
            data = self
                .rewriter
                .dep_info(&String::from_utf8_lossy(&data))
                .into_bytes();
        }
        // Rewriting removed the sandbox path from `.d` files; anything left in a
        // file is a path rustc did not remap and a local build would not contain.
        if !scan_exempt(&path) && self.needles.iter().any(|n| contains_bytes(&data, n)) {
            let file = path.path.rsplit(['\\', '/']).next().unwrap_or("");
            tracing::info!(
                crate_name = crate::proto::log_safe(&self.spec.crate_name).as_str(),
                file,
                "output embeds the sandbox path"
            );
            for h in self.stored.drain(..) {
                if !self.spec.inputs.iter().any(|i| i.hash == h) {
                    let _ = self.ctx.store.remove(self.ctx.owner, &h);
                }
            }
            self.send(ExecEvent::Tainted(path)).await?;
            return Err(anyhow::Error::from(ExecAborted::Tainted));
        }
        let hash = BlobHash::of(&data);
        if !self.spec.no_retain {
            match self
                .ctx
                .store
                .put(self.ctx.owner, &self.ctx.key, &hash, &data)
            {
                Ok(()) => self.stored.push(hash),
                // The result is still delivered; only the later cache hit is lost.
                Err(e) => tracing::warn!("could not store output {hash:?}: {e:#}"),
            }
        }
        self.emitted.insert(path.clone(), hash);
        self.send(ExecEvent::Output { path, hash, data }).await
    }

    async fn stderr_line(&mut self, line: &str) -> anyhow::Result<()> {
        if let Some((file, _emit)) = rewrite::artifact(line) {
            // The submitter must have the file before cargo sees the notice.
            let sandbox_cwd = sandbox_path(self.map, &self.spec.cwd)?;
            let p = Path::new(&file);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                sandbox_cwd.join(p)
            };
            let client = self
                .map
                .from_sandbox(&abs, self.spec.cwd.style)
                .context("artifact notification points outside the sandbox")?;
            let data = crabfarm_compiler::artifacts::read_output(&abs).context("read artifact")?;
            self.output(client, data).await?;
        }
        self.send(ExecEvent::Stderr(self.rewriter.stderr_line(line)))
            .await
    }
}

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
    let style = spec.cwd.style;

    // 1. Materialize inputs.
    let mut input_info: HashMap<ClientPath, (BlobHash, u64)> = HashMap::new();
    let mut written: u64 = 0;
    for input in &spec.inputs {
        if cancel.is_cancelled() {
            return Err(anyhow::Error::from(ExecAborted::Cancelled));
        }
        let dst = sandbox_path(map, &input.path)?;
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        let data = ctx
            .store
            .get(ctx.owner, &ctx.key, &input.hash)
            .with_context(|| format!("input {}", input.path.path))?;
        // The declared sizes were checked up front; the real ones are checked
        // again before every write.
        written = written.saturating_add(data.len() as u64);
        if written > guard::MAX_MATERIALIZED_BYTES {
            bail!("job inputs exceed {} bytes", guard::MAX_MATERIALIZED_BYTES);
        }
        std::fs::write(&dst, &data).with_context(|| format!("write input {}", input.path.path))?;
        #[cfg(unix)]
        if input.executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755))?;
        }
        input_info.insert(input.path.clone(), (input.hash, data.len() as u64));
        // Large jobs have hundreds of files; let other tasks run in between.
        tokio::task::yield_now().await;
    }
    for d in spec.dirs.iter().chain([&spec.out_dir, &spec.cwd]) {
        let dir = sandbox_path(map, d)?;
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    }

    // 2. Arguments: our remaps first, so the user's own remaps (later) win.
    let remaps = map.remaps(spec_paths(spec));
    let mut args: Vec<String> = Vec::new();
    for (from, to) in &remaps {
        args.push("--remap-path-prefix".into());
        args.push(format!("{from}={to}"));
    }
    args.extend(render_job_args(spec, map, toolchain, &ctx.jobs_dir));
    args.extend(dylib_install_name_args(spec));

    let rewriter = Rewriter {
        pairs: remaps,
        client_windows: style == crate::proto::PathStyle::Windows,
    };

    // 3. Environment and process.
    let mut cmd = std::process::Command::new(&toolchain.rustc);
    cmd.args(&args);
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
    // After the environment: configure() sets the MAKEFLAGS family.
    ctx.jobserver.client.configure(&mut cmd);
    crate::proctree::configure(&mut cmd);
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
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
        cancel,
        deadline,
        ctx,
        spec,
        map,
        rewriter: &rewriter,
        events,
        emitted: HashMap::new(),
        needles: sandbox_needles(map),
        stored: Vec::new(),
    };

    let outcome = async {
        em.send(ExecEvent::Started).await?;
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(anyhow::Error::from(ExecAborted::Cancelled)),
                _ = tokio::time::sleep_until(deadline) => return Err(anyhow::Error::from(ExecAborted::Timeout)),
                line = rx.recv() => match line {
                    Some(Line::Err(l)) => { em.diagnostics.admit(l.len())?; em.stderr_line(&l).await?; },
                    Some(Line::Out(l)) => { em.diagnostics.admit(l.len())?; em.send(ExecEvent::Stdout(rewriter.text(&l))).await?; },
                    Some(Line::Oversized) => bail!("diagnostic line exceeds budget"),
                    None => break,
                },
            }
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(anyhow::Error::from(ExecAborted::Cancelled)),
            _ = tokio::time::sleep_until(deadline) => Err(anyhow::Error::from(ExecAborted::Timeout)),
            st = child.wait() => Ok(st.context("wait for rustc")?),
        }
    }
    .await;

    let status = match outcome {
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
            let data = crabfarm_compiler::artifacts::read_output(&f).context("read output")?;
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
                rewriter
                    .dep_info(&String::from_utf8_lossy(&data))
                    .into_bytes()
            } else {
                data.clone()
            };
            if em.emitted.get(&client) == Some(&BlobHash::of(&sent)) {
                continue;
            }
            em.output(client, data).await?;
        }
    }
    em.send(ExecEvent::Exit(code)).await
}

#[cfg(test)]
mod tests;
