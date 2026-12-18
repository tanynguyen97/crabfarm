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

/// Locate the desktop companion beside a command-line executable.
pub fn companion_path(cli_exe: &Path) -> anyhow::Result<PathBuf> {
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
/// used: coalesced file markers ask the owner to restore its window or quit.
pub struct Instance {
    lock: File,
    request: PathBuf,
    quit: PathBuf,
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
        let quit = directory.join(format!("{key}.quit"));
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join(format!("{key}.lock")))
            .context("open UI instance lock")?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Self {
                lock,
                request,
                quit,
            })),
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

    /// Ask a running companion beside `exe` to quit and wait (bounded) until it
    /// has released its instance, so its files can be replaced or removed.
    /// Returns whether the quit wait ended with the instance still held.
    pub fn request_quit(home: &Path, exe: &Path, wait: std::time::Duration) -> bool {
        let Ok(exe) = exe.canonicalize() else {
            return false;
        };
        let identity = exe.as_os_str().to_string_lossy();
        #[cfg(windows)]
        let identity = identity.to_lowercase();
        let key = blake3::hash(identity.as_bytes()).to_hex();
        let directory = home.join("ui-instances");
        if !directory.is_dir() {
            return false;
        }
        let lock_path = directory.join(format!("{key}.lock"));
        let Ok(lock) = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
        else {
            return false;
        };
        if lock.try_lock().is_ok() {
            return false;
        }
        let marker = directory.join(format!("{key}.quit"));
        let deadline = std::time::Instant::now() + wait;
        while std::time::Instant::now() < deadline {
            // Leave the marker in place once written: the owner removes it on
            // exit, and a second write could race that removal.
            let _ = std::fs::write(&marker, b"");
            std::thread::sleep(std::time::Duration::from_millis(100));
            if lock.try_lock().is_ok() {
                let _ = std::fs::remove_file(&marker);
                return false;
            }
        }
        !lock.try_lock().is_ok()
    }

    /// Cheap check for the UI's filtered transport timer.
    pub fn open_requested(&self) -> bool {
        self.request.is_file()
    }

    /// Consume at most one coalesced request, without blocking the render thread.
    pub fn take_open_request(&self) -> bool {
        std::fs::remove_file(&self.request).is_ok()
    }

    /// Consume a quit request from another process (an update or uninstall).
    pub fn take_quit_request(&self) -> bool {
        std::fs::remove_file(&self.quit).is_ok()
    }

    /// Cheap check for the same filtered transport timer as an open request.
    pub fn quit_requested(&self) -> bool {
        self.quit.is_file()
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
