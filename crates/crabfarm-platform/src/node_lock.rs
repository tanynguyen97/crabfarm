//! Exclusive, operating-system managed ownership of a node data directory.
use anyhow::Context;
use std::path::Path;

/// Held for the life of the node; released by the OS even after a crash.
pub struct NodeLock {
    file: std::fs::File,
}

impl NodeLock {
    /// Acquire before logging, sweeping jobs or binding ports.
    pub fn acquire(data_dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(data_dir)
            .with_context(|| format!("create {}", data_dir.display()))?;
        let path = data_dir.join("node.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("open {}", path.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(std::fs::TryLockError::WouldBlock) => anyhow::bail!(
                "another crabfarm node is already running with this data directory ({}); stop it first, or set CRABFARM_HOME to run a second node",
                data_dir.display()
            ),
            Err(std::fs::TryLockError::Error(e)) => {
                Err(e).with_context(|| format!("lock {}", path.display()))
            }
        }
    }

    /// Probe without creating a directory or file. Sharing violations count as held.
    pub fn is_held(data_dir: &Path) -> bool {
        let file = match std::fs::File::open(data_dir.join("node.lock")) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            Err(_) => return true,
        };
        match file.try_lock_shared() {
            Ok(()) => {
                let _ = file.unlock();
                false
            }
            Err(std::fs::TryLockError::WouldBlock) => true,
            Err(std::fs::TryLockError::Error(_)) => false,
        }
    }
}

impl Drop for NodeLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}
