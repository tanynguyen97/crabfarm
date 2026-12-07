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

/// A reachable status and ownership are distinct: the node can be starting,
/// stopping, or unavailable while another operation owns the home.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Stopped,
    OwnedWithoutStatus,
    Ready,
}

impl Readiness {
    pub fn from_observation(owned: bool, reachable: bool) -> Self {
        match (owned, reachable) {
            (true, true) => Self::Ready,
            (true, false) => Self::OwnedWithoutStatus,
            (false, _) => Self::Stopped,
        }
    }
}

pub const START_CONFIRM_TIMEOUT: Duration = Duration::from_secs(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    Requested,
    HomeAlreadyOwned,
}

/// A successful spawn only requests a start; callers may observe readiness
/// asynchronously or use their own bounded wait.
pub fn request_start(data_dir: &Path, daemon: &Path) -> anyhow::Result<Launch> {
    if node_running(data_dir) {
        return Ok(Launch::HomeAlreadyOwned);
    }
    crate::service::launch_detached(daemon)?;
    Ok(Launch::Requested)
}

pub fn wait_for_readiness(data_dir: &Path, timeout: Duration) -> Readiness {
    let deadline = Instant::now() + timeout;
    loop {
        let owned = node_running(data_dir);
        if owned && crate::status::query_status(data_dir).is_some() {
            return Readiness::Ready;
        }
        if Instant::now() >= deadline {
            return Readiness::from_observation(owned, false);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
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
