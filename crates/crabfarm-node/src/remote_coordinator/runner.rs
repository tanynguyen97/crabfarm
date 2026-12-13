use super::*;
use anyhow::Context;
use crabfarm_compiler::artifacts::{DiagnosticBudget, MAX_DIAGNOSTIC_LINE};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::time::Instant;

pub(super) async fn run(
    mut command: Command,
    cancel: &CancellationToken,
    timeout: Duration,
    lines: mpsc::Sender<(bool, String)>,
) -> anyhow::Result<i32> {
    let deadline = Instant::now()
        .checked_add(timeout)
        .context("invalid coordinator deadline")?;
    anyhow::ensure!(
        !cancel.is_cancelled(),
        "remote build cancelled before Cargo start"
    );
    anyhow::ensure!(
        Instant::now() < deadline,
        "coordinator build deadline expired before Cargo start"
    );
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Start suspended; the primary thread can only run once its process is
    // inside our private, non-breakaway kill-on-close job.
    crate::proctree::configure(&mut command);
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .context("start coordinator Cargo")?;
    let tree = match crate::proctree::ProcessTree::adopt(&child) {
        Ok(tree) => tree,
        Err(error) => {
            child
                .kill()
                .await
                .context("stop unadopted suspended Cargo process")?;
            return Err(error.context("cannot own the coordinator Cargo process tree"));
        }
    };
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let budget = std::sync::Mutex::new(DiagnosticBudget::default());
    let finish = async {
        let (status, (), ()) = tokio::try_join!(
            async {
                let status = child.wait().await?;
                // A background descendant can outlive Cargo with an inherited
                // pipe. End it before awaiting EOF from the pipe readers.
                tree.kill();
                Ok::<_, anyhow::Error>(status)
            },
            pipe(stdout, false, &lines, &budget),
            pipe(stderr, true, &lines, &budget),
        )?;
        anyhow::Ok(status)
    };
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(anyhow::anyhow!("remote build cancelled")),
        _ = tokio::time::sleep_until(deadline) => Err(anyhow::anyhow!("coordinator build deadline expired")),
        status = finish => status,
    };
    tree.kill();
    // Termination is asynchronous. Do not release the workspace or capacity
    // while the kernel still has live members of this build's job. Drop is
    // also safe if the session task itself is aborted during an await.
    tokio::time::timeout(Duration::from_secs(5), async {
        child.wait().await?;
        while !tree.is_empty()? {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        anyhow::Ok(())
    })
    .await
    .context("deadline reaping coordinator process tree")??;
    result?
        .code()
        .context("coordinator Cargo exited without an exit code")
}

async fn pipe(
    source: impl AsyncRead + Unpin,
    stderr: bool,
    lines: &mpsc::Sender<(bool, String)>,
    budget: &std::sync::Mutex<DiagnosticBudget>,
) -> anyhow::Result<()> {
    let mut source = BufReader::new(source);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let mut bounded = (&mut source).take(MAX_DIAGNOSTIC_LINE as u64 + 1);
        if bounded.read_until(b'\n', &mut buf).await? == 0 {
            return Ok(());
        }
        anyhow::ensure!(
            buf.len() <= MAX_DIAGNOSTIC_LINE,
            "diagnostic line exceeds budget"
        );
        if buf.last() == Some(&b'\n') {
            buf.pop();
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
        }
        let line = String::from_utf8_lossy(&buf).into_owned();
        crate::node::lock(budget).admit(line.len())?;
        lines
            .send((stderr, line))
            .await
            .map_err(|_| anyhow::anyhow!("diagnostics receiver disconnected"))?;
    }
}
