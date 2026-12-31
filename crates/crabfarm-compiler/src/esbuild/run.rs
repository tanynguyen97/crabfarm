//! Bounded child execution with stdin, and atomic single-file publication.

use crate::proctree::{self, ProcessTree};
use anyhow::Context;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The child was aborted by cancellation and killed.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("tool execution cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// The child did not finish in time and was killed.
#[derive(Debug)]
pub struct TimedOut(pub Duration);

impl std::fmt::Display for TimedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "tool timed out after {} ms", self.0.as_millis())
    }
}

impl std::error::Error for TimedOut {}

pub(super) struct Captured {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

type Drained = mpsc::Receiver<std::io::Result<(Vec<u8>, bool)>>;

/// Read to the end, keeping at most `limit` bytes and noting the overflow. The
/// pipe is always drained so the child never blocks on a full pipe.
fn drain(mut pipe: impl Read + Send + 'static, limit: usize) -> Drained {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut overflow = false;
        let mut chunk = [0u8; 16 * 1024];
        let result = loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break Ok((kept, overflow)),
                Ok(n) => {
                    let room = limit.saturating_sub(kept.len());
                    kept.extend_from_slice(&chunk[..n.min(room)]);
                    overflow |= n > room;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        let _ = sender.send(result);
    });
    receiver
}

type Writer = mpsc::Receiver<std::io::Result<()>>;

/// Feed `bytes` to the child's stdin on a thread that reports through a channel,
/// like the readers: a process that keeps the pipe open without reading must
/// not outlive the deadline.
pub(super) fn spawn_writer(mut pipe: std::process::ChildStdin, bytes: Vec<u8>) -> Writer {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = match pipe.write_all(&bytes) {
            // The tool may stop reading early (for example after a fatal error);
            // its own exit status and diagnostics then explain why.
            Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e),
            _ => Ok(()),
        };
        let _ = sender.send(result);
    });
    receiver
}

/// Wait for the writer until `deadline`; a late writer is a [`TimedOut`].
pub(super) fn finish_writer(
    writer: &Writer,
    deadline: Instant,
    timeout: Duration,
) -> anyhow::Result<()> {
    writer
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| anyhow::Error::new(TimedOut(timeout)))?
        .context("write tool stdin")
}

/// Run `cmd` with `stdin` fed to it, within `timeout`. Exceeding the stdout
/// limit is an error; stderr beyond its limit is truncated with a note. On a
/// timeout the whole process tree is killed and the error is [`TimedOut`].
pub(super) fn run_bounded(
    cmd: Command,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    max_stdout: usize,
    max_stderr: usize,
) -> anyhow::Result<Captured> {
    run_bounded_cancellable(cmd, stdin, timeout, max_stdout, max_stderr, None)
}

pub(super) fn run_bounded_cancellable(
    mut cmd: Command,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    max_stdout: usize,
    max_stderr: usize,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<Captured> {
    let deadline = Instant::now() + timeout;
    proctree::configure(&mut cmd);
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("spawn tool")?;
    let mut tree = match ProcessTree::adopt_std(&child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let stdout = drain(child.stdout.take().expect("piped stdout"), max_stdout);
    let stderr = drain(child.stderr.take().expect("piped stderr"), max_stderr);
    let writer = stdin.map(|bytes| spawn_writer(child.stdin.take().expect("piped stdin"), bytes));
    let result = (|| {
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(anyhow::Error::new(Cancelled));
            }
            if Instant::now() >= deadline {
                return Err(anyhow::Error::new(TimedOut(timeout)));
            }
            std::thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(10)),
            );
        };
        let left = || deadline.saturating_duration_since(Instant::now());
        let (stdout, out_overflow) = stdout
            .recv_timeout(left())
            .map_err(|_| anyhow::Error::new(TimedOut(timeout)))??;
        let (mut stderr, err_overflow) = stderr
            .recv_timeout(left())
            .map_err(|_| anyhow::Error::new(TimedOut(timeout)))??;
        if let Some(writer) = writer {
            finish_writer(&writer, deadline, timeout)?;
        }
        anyhow::ensure!(!out_overflow, "tool output exceeds {max_stdout} bytes");
        if err_overflow {
            stderr.extend_from_slice(b"\n[diagnostics truncated]\n");
        }
        anyhow::Ok(Captured {
            status,
            stdout,
            stderr,
        })
    })();
    if result.is_err() {
        tree.kill();
        let _ = child.kill();
        let _ = child.wait();
    }
    tree.finished();
    result
}

/// Replace `path` with `bytes` so a reader sees the old or the new file, never
/// a partial one: write a temporary file in the same directory, sync it, then
/// rename it over `path`. The temporary file is removed on every failure.
pub(super) fn publish_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let name = path.file_name().context("the output needs a file name")?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut tag = [0u8; 8];
    rand::fill(&mut tag[..]);
    let tag: String = tag.iter().map(|b| format!("{b:02x}")).collect();
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".cf-tmp-{tag}"));
    let tmp = parent.join(tmp_name);
    let write = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(e) = write {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("write {}", tmp.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("publish {}", path.display()));
    }
    Ok(())
}
