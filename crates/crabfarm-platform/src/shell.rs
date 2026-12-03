//! Explicit, user-initiated shell actions. Nothing here runs on its own.
//!
//! Only the directory the user asked for is opened, in the platform's file
//! manager. The child is not waited for, is not part of any job tree, and gets
//! no console window.

use anyhow::Context;
use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(test)]
mod tests;

/// The file manager command for this platform.
fn program() -> &'static str {
    if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

/// Open an existing directory in the platform file manager.
pub fn open_directory(path: &Path) -> anyhow::Result<()> {
    open_with(path, |program, path| {
        let mut cmd = Command::new(program);
        cmd.arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::proctree::no_window(&mut cmd);
        cmd.spawn()
            .with_context(|| format!("start {program} for the cache directory"))?;
        Ok(())
    })
}

/// Validate the target before any process is started; `launch` is injectable so
/// the validation can be tested without opening a file manager.
fn open_with(
    path: &Path,
    launch: impl FnOnce(&str, &Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    anyhow::ensure!(path.is_dir(), "not an existing directory");
    launch(program(), path)
}
