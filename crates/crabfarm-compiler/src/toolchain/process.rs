//! Bounded compiler queries and recorded-child process helpers.

use anyhow::{Context, bail};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const KILL_TIMEOUT: Duration = Duration::from_secs(10);

// ---- process helpers ----

/// Wait for `child` up to `timeout`; on timeout kill exactly this child.
pub(super) fn wait_with_timeout(
    child: &mut std::process::Child,
    timeout: Duration,
) -> anyhow::Result<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(s) = child.try_wait().context("wait for child")? {
            return Ok(s);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("child timed out after {} s", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Run a command, return stdout as text; stderr is discarded.
pub(super) fn run_capture(mut cmd: Command, timeout: Duration) -> anyhow::Result<String> {
    crate::proctree::no_window(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().context("spawn")?;
    let mut stdout = child.stdout.take().context("no stdout pipe")?;
    // Reader thread so a full pipe cannot stall the child while we poll.
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let status = wait_with_timeout(&mut child, timeout)?;
    let buf = reader.join().unwrap_or_default();
    if !status.success() {
        bail!("exited with {status}");
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Run the kill helper with a timeout (the helper itself can hang).
fn run_kill_helper(mut cmd: Command) {
    crate::proctree::no_window(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match cmd.spawn() {
        Ok(mut child) => {
            if let Err(e) = wait_with_timeout(&mut child, KILL_TIMEOUT) {
                tracing::warn!("kill helper: {e:#}");
            }
        }
        Err(e) => tracing::warn!("kill helper did not start: {e}"),
    }
}

#[cfg(windows)]
pub(super) fn kill_pid(pid: u32) {
    // Only called with a PID this module spawned and recorded.
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
    run_kill_helper(cmd);
}

#[cfg(not(windows))]
pub(super) fn kill_pid(pid: u32) {
    let mut cmd = Command::new("kill");
    cmd.args(["-KILL", &pid.to_string()]);
    run_kill_helper(cmd);
}

#[cfg(test)]
mod tests;
