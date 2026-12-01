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
mod tests {
    use super::*;

    #[test]
    fn no_node_means_not_running_and_stop_is_a_noop() {
        let d = tempfile::tempdir().unwrap();
        assert!(!node_running(d.path()));
        assert!(!stop_node(d.path(), Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn the_probe_creates_nothing() {
        let d = tempfile::tempdir().unwrap();
        let missing = d.path().join("not-yet/data");
        assert!(!node_running(&missing));
        assert!(!missing.exists());
        let empty = d.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert!(!node_running(&empty));
        assert!(!empty.join("node.lock").exists());
    }

    #[test]
    fn a_released_lock_is_not_running() {
        let d = tempfile::tempdir().unwrap();
        drop(node::NodeLock::acquire(d.path()).unwrap());
        assert!(!node_running(d.path()));
    }

    #[test]
    fn a_held_lock_counts_as_running() {
        let d = tempfile::tempdir().unwrap();
        let _lock = node::NodeLock::acquire(d.path()).unwrap();
        assert!(node_running(d.path()));
    }
}
