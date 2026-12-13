//! Remote Build admission and coordinator-owned Cargo execution.

use crate::proto::Message;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

const QUEUE_WAIT: Duration = Duration::from_secs(30);

/// Keep the single coordinator slot and the node's update-idle guard until the
/// session has finished cleanup. This capacity is independent of rustc slots.
#[must_use]
pub struct BuildPermit {
    _slot: OwnedSemaphorePermit,
    _work: crate::node::Work,
}

impl crate::node::Node {
    /// Called on the authenticated, profile-checked connection before Ready.
    pub async fn admit_remote_build(
        &self,
        link: &mut crate::link::Link,
    ) -> anyhow::Result<BuildPermit> {
        let slot = reserve(
            self.cfg.remote_build,
            &self.remote_build_sem,
            &mut link.rx,
            &self.shutdown,
        )
        .await?;
        let work = self.update_idle.admit(&self.shutdown).ok_or_else(|| {
            anyhow::anyhow!("coordinator shutdown: retry on another available peer")
        })?;
        Ok(BuildPermit {
            _slot: slot,
            _work: work,
        })
    }
}

async fn reserve(
    enabled: bool,
    slots: &Arc<Semaphore>,
    incoming: &mut mpsc::Receiver<Message>,
    shutdown: &CancellationToken,
) -> anyhow::Result<OwnedSemaphorePermit> {
    anyhow::ensure!(
        enabled,
        "coordinator has not opted in: set remote_build = true in its config.toml and restart the node, or select another peer"
    );
    tokio::select! {
        biased;
        _ = shutdown.cancelled() => anyhow::bail!("coordinator shutdown: retry on another available peer"),
        message = incoming.recv() => match message {
            Some(Message::Cancel) => anyhow::bail!("remote build cancelled before admission"),
            None => anyhow::bail!("client disconnected before admission"),
            Some(_) => anyhow::bail!("unexpected frame before admission: wait for the coordinator to accept the request"),
        },
        _ = tokio::time::sleep(QUEUE_WAIT) => anyhow::bail!("coordinator busy: queue deadline expired; retry later or select another opted-in peer"),
        slot = slots.clone().acquire_owned() => Ok(slot?),
    }
}

/// Execute the negotiated coordinator command with bounded diagnostics. The
/// caller chooses the timeout from node policy, holds the admission permit,
/// and cancels on disconnect or shutdown.
pub async fn run_cargo(
    command: Command,
    cancel: &CancellationToken,
    timeout: Duration,
    lines: mpsc::Sender<(bool, String)>,
) -> anyhow::Result<i32> {
    #[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
    {
        runner::run(command, cancel, timeout, lines).await
    }
    #[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
    {
        let _ = (command, cancel, timeout, lines);
        anyhow::bail!("incompatible Remote Build coordinator: select a Windows x64 MSVC peer")
    }
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
mod runner;

#[cfg(test)]
mod tests;
