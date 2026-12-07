//! Bounded synchronous capture for short, non-interactive tool probes.
use crate::proctree::{self, ProcessTree};
use anyhow::Context;
use std::{
    io::Read,
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub fn run(command: &mut Command, timeout: Duration, max_bytes: usize) -> anyhow::Result<Output> {
    let deadline = Instant::now() + timeout;
    proctree::configure(command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("spawn tool probe")?;
    let mut tree = match ProcessTree::adopt_std(&child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    fn drain(
        mut pipe: impl Read + Send + 'static,
        limit: usize,
    ) -> mpsc::Receiver<std::io::Result<Vec<u8>>> {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = pipe
                .by_ref()
                .take((limit as u64).saturating_add(1))
                .read_to_end(&mut bytes)
                .and_then(|_| {
                    if bytes.len() > limit {
                        Err(std::io::Error::other("tool probe output exceeds limit"))
                    } else {
                        Ok(bytes)
                    }
                });
            let _ = sender.send(result);
        });
        receiver
    }
    let stdout = drain(child.stdout.take().expect("piped stdout"), max_bytes);
    let stderr = drain(child.stderr.take().expect("piped stderr"), max_bytes);
    let result = (|| {
        let stdout = stdout.recv_timeout(deadline.saturating_duration_since(Instant::now()))??;
        let stderr = stderr.recv_timeout(deadline.saturating_duration_since(Instant::now()))??;
        loop {
            if let Some(status) = child.try_wait()? {
                return anyhow::Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            anyhow::ensure!(Instant::now() < deadline, "tool probe timed out");
            std::thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(10)),
            );
        }
    })();
    if result.is_err() {
        tree.kill();
        let _ = child.kill();
        let _ = child.wait();
    }
    tree.finished();
    result
}
