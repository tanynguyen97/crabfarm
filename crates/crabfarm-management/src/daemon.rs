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

/// Request a race-free idle shutdown. An old or unreachable node is never
/// stopped by this path; the caller can retry later.
pub fn stop_node_if_idle(data_dir: &Path, timeout: Duration) -> anyhow::Result<bool> {
    if !node_running(data_dir) {
        return Ok(true);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let accepted = rt.block_on(async {
        let mut conn =
            match tokio::time::timeout(Duration::from_secs(3), ipc::connect(data_dir)).await {
                Ok(Ok(conn)) => conn,
                _ => return false,
            };
        if conn.send(&Message::ShutdownIfIdle).await.is_err() {
            return false;
        }
        // Successful shutdown closes the connection; a busy node explicitly
        // replies with Error. Older nodes also close it but retain their lock.
        !matches!(
            tokio::time::timeout(Duration::from_secs(3), conn.recv()).await,
            Ok(Ok(Some(_))) | Err(_)
        )
    });
    if !accepted {
        return Ok(false);
    }
    let deadline = Instant::now() + timeout;
    while node_running(data_dir) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(!node_running(data_dir))
}

pub fn stop_node(data_dir: &Path, timeout: Duration) -> anyhow::Result<bool> {
    if !node_running(data_dir) {
        return Ok(false);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("start async runtime")?;
    let deadline = Instant::now() + timeout;
    rt.block_on(async {
        loop {
            // Ownership precedes IPC publication at startup. Retry connection
            // failures within the same deadline, never bypass authentication.
            // A starting node has no readiness IPC yet, so also try its
            // shutdown-only startup endpoint (separate discovery files)
            // before retrying: that is what lets a stop interrupt a cold
            // toolchain scan instead of waiting for it.
            if !node_running(data_dir) {
                return anyhow::Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let conn = match tokio::time::timeout(remaining, ipc::connect(data_dir)).await {
                Ok(Ok(conn)) => Some(conn),
                _ => {
                    let startup_remaining = deadline.saturating_duration_since(Instant::now());
                    match tokio::time::timeout(startup_remaining, ipc::connect_startup(data_dir))
                        .await
                    {
                        Ok(Ok(conn)) => Some(conn),
                        _ => None,
                    }
                }
            };
            if let Some(mut conn) = conn {
                tokio::time::timeout(
                    deadline.saturating_duration_since(Instant::now()),
                    conn.send(&Message::Shutdown),
                )
                .await
                .context("timed out sending authenticated node shutdown")??;
                return Ok(());
            }
            if Instant::now() >= deadline {
                anyhow::bail!(
                    "a node holds the data directory but does not answer on local IPC within {} s",
                    timeout.as_secs()
                );
            }
            tokio::time::sleep(
                Duration::from_millis(100).min(deadline.saturating_duration_since(Instant::now())),
            )
            .await;
        }
    })?;
    if !node_running(data_dir) {
        return Ok(true);
    }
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
