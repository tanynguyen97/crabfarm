//! Remote Build admission and coordinator-owned Cargo execution.

use crate::proto::Message;
use std::process::Command;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const QUEUE_WAIT: Duration = Duration::from_secs(30);

/// Keep the coordinator slot and the node's update-idle guard until the
/// session has finished cleanup. This capacity is independent of rustc slots.
#[must_use]
pub struct BuildPermit {
    _slot: crate::node::CapacityPermit,
    _work: crate::node::Work,
}

impl crate::node::Node {
    /// Called on the authenticated, profile-checked connection before Ready.
    pub async fn admit_remote_build(
        &self,
        link: &mut crate::link::Link,
    ) -> anyhow::Result<BuildPermit> {
        let slot = reserve(self, &mut link.rx).await?;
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
    node: &crate::node::Node,
    incoming: &mut mpsc::Receiver<Message>,
) -> anyhow::Result<crate::node::CapacityPermit> {
    let deadline = tokio::time::Instant::now() + QUEUE_WAIT;
    loop {
        // Register before checking settings and capacity so a reload between
        // the check and the wait is not missed.
        let changed = node.settings_changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        tokio::select! {
            biased;
            _ = node.shutdown.cancelled() => anyhow::bail!("coordinator shutdown: retry on another available peer"),
            message = incoming.recv() => match message {
                Some(Message::Cancel) => anyhow::bail!("remote build cancelled before admission"),
                None => anyhow::bail!("client disconnected before admission"),
                Some(_) => anyhow::bail!("unexpected frame before admission: wait for the coordinator to accept the request"),
            },
            _ = &mut changed => continue,
            _ = tokio::time::sleep_until(deadline) => anyhow::bail!("coordinator busy: queue deadline expired; retry later or select another opted-in peer"),
            result = async {
                if let Some(slot) = node.try_reserve_remote_build()? {
                    return Ok(Some(slot));
                }
                node.remote_build_sem.wait_until_available().await;
                Ok::<_, anyhow::Error>(None)
            } => {
                if let Some(slot) = result? {
                    return Ok(slot);
                }
            }
        }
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
