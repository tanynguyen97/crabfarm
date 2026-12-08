//! Detached desktop launch and OS-managed singleton ownership, shared by CLI/UI.
use anyhow::Context;
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
};

/// Launch the companion beside this CLI. The companion arbitrates concurrent
/// launches before opening a window, and requests that an existing window open.
pub fn launch(cli_exe: &Path) -> anyhow::Result<()> {
    crate::service::launch_detached(&companion_path(cli_exe)?)
}

fn companion_path(cli_exe: &Path) -> anyhow::Result<PathBuf> {
    let name = format!("crabfarm-ui{}", std::env::consts::EXE_SUFFIX);
    let path = cli_exe
        .parent()
        .context("crabfarm has no parent directory")?
        .join(&name);
    anyhow::ensure!(
        path.is_file(),
        "{name} not found next to {}; install the desktop companion beside crabfarm",
        cli_exe.display()
    );
    Ok(path)
}

/// Held for the entire UI lifetime. A separate executable or data home gets its
/// own instance, preserving development worktree isolation. No network IPC is
/// used: a coalesced file marker asks the owner to restore its window.
pub struct Instance {
    lock: File,
    request: PathBuf,
}

impl Instance {
    /// Returns None after asking the existing owner to open its window. Lock
    /// acquisition is atomic across processes and is released even after a crash.
    pub fn acquire_or_notify(home: &Path, exe: &Path) -> anyhow::Result<Option<Self>> {
        let exe = exe.canonicalize().context("resolve UI executable")?;
        let identity = exe.as_os_str().to_string_lossy();
        #[cfg(windows)]
        let identity = identity.to_lowercase();
        let key = blake3::hash(identity.as_bytes()).to_hex();
        let directory = home.join("ui-instances");
        std::fs::create_dir_all(&directory).context("create UI instance directory")?;
        let request = directory.join(format!("{key}.open"));
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join(format!("{key}.lock")))
            .context("open UI instance lock")?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Self { lock, request })),
            Err(std::fs::TryLockError::WouldBlock) => {
                // create_new coalesces requests without truncating a marker the
                // owner is concurrently consuming. There is no payload to log.
                match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(request)
                {
                    Ok(_) => Ok(None),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
                    Err(e) => Err(e).context("request existing UI window"),
                }
            }
            Err(std::fs::TryLockError::Error(e)) => Err(e).context("lock UI instance"),
        }
    }

    /// Cheap check for the UI's filtered transport timer.
    pub fn open_requested(&self) -> bool {
        self.request.is_file()
    }

    /// Consume at most one coalesced request, without blocking the render thread.
    pub fn take_open_request(&self) -> bool {
        std::fs::remove_file(&self.request).is_ok()
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // Keep the lock file: unlinking it could let two owners lock different
        // file objects. The OS also releases this lock on abnormal termination.
        let _ = self.lock.unlock();
    }
}

#[cfg(test)]
mod tests;
