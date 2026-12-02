//! Node liveness probes and authenticated shutdown; no runtime dependency.
#[cfg(test)]
use crate::node;
use crate::{ipc, proto::Message};
use anyhow::Context;
use std::path::Path;
use std::time::{Duration, Instant};

pub const STOP_TIMEOUT: Duration = Duration::from_secs(20);

pub fn node_running(data_dir: &Path) -> bool {
    crabfarm_platform::node_lock::NodeLock::is_held(data_dir)
}

pub fn stop_node(data_dir: &Path, timeout: Duration) -> anyhow::Result<bool> {
    if !node_running(data_dir) {
        return Ok(false);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("start async runtime")?;
    rt.block_on(async {
        let mut conn = ipc::connect(data_dir)
            .await
            .context("a node holds the data directory but does not answer on local IPC")?;
        conn.send(&Message::Shutdown).await?;
        anyhow::Ok(())
    })?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !node_running(data_dir) {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    anyhow::bail!(
        "the node was asked to stop but is still running after {} s",
        timeout.as_secs()
    )
}

#[cfg(test)]
mod tests;
