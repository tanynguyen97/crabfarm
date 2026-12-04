//! Host targets and installer-owned installation detection.

use anyhow::Context;
use std::path::{Path, PathBuf};

/// The release archive name for this build (`install.sh` platforms).
pub fn host_target() -> Option<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("x86_64-unknown-linux-gnu")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("aarch64-unknown-linux-gnu")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("x86_64-apple-darwin")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("aarch64-apple-darwin")
    } else {
        None
    }
}

// ------------------------------------------------------------------ installs

/// How this executable was installed, which decides how it is updated.
#[derive(Debug, PartialEq, Eq)]
pub enum InstallKind {
    /// The Windows setup (its uninstall entry names this folder).
    WindowsSetup(PathBuf),
    /// `install.sh`: its folder (`~/.local/bin`, or `CRABFARM_BIN_DIR` when
    /// that is set now), with crabfarm, crabfarmd and cargo-crabfarm in it.
    Script(PathBuf),
    /// `cargo install` (`$CARGO_HOME/bin`).
    Cargo,
    /// Anything else: an unpacked zip, a build tree.
    Other(PathBuf),
}

fn same_dir(a: &Path, b: &Path, windows: bool) -> bool {
    let n = |p: &Path| {
        let s = p.to_string_lossy();
        let s = s.trim_end_matches(['\\', '/']);
        if windows {
            s.replace('/', "\\").to_lowercase()
        } else {
            s.to_string()
        }
    };
    n(a) == n(b)
}

pub fn install_kind(
    exe_dir: &Path,
    windows: bool,
    setup_location: Option<&Path>,
    cargo_home: Option<&Path>,
    script_dirs: &[PathBuf],
    has_siblings: bool,
) -> InstallKind {
    if windows && setup_location.is_some_and(|l| same_dir(l, exe_dir, true)) {
        return InstallKind::WindowsSetup(exe_dir.to_path_buf());
    }
    if cargo_home.is_some_and(|h| same_dir(&h.join("bin"), exe_dir, windows)) {
        return InstallKind::Cargo;
    }
    // Only the folders install.sh installs into: a build tree has the same
    // three programs side by side and must never be overwritten.
    if !windows && has_siblings && script_dirs.iter().any(|d| same_dir(d, exe_dir, false)) {
        return InstallKind::Script(exe_dir.to_path_buf());
    }
    InstallKind::Other(exe_dir.to_path_buf())
}

#[cfg(windows)]
pub fn setup_location() -> Option<PathBuf> {
    let v = crate::winreg::read_str(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\crabfarm",
        "InstallLocation",
    )
    .ok()??;
    Some(PathBuf::from(v.value))
}

#[cfg(not(windows))]
pub fn setup_location() -> Option<PathBuf> {
    None
}

pub fn this_install() -> anyhow::Result<InstallKind> {
    let exe = std::env::current_exe().context("cannot find my own executable")?;
    let dir = exe.parent().context("crabfarm has no parent directory")?;
    let suffix = std::env::consts::EXE_SUFFIX;
    let siblings = ["crabfarmd", "cargo-crabfarm"]
        .iter()
        .all(|n| dir.join(format!("{n}{suffix}")).is_file());
    let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf());
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".cargo")));
    let mut script_dirs: Vec<PathBuf> = home.iter().map(|h| h.join(".local/bin")).collect();
    if let Some(d) = std::env::var_os("CRABFARM_BIN_DIR").filter(|d| !d.is_empty()) {
        script_dirs.push(PathBuf::from(d));
    }
    Ok(install_kind(
        dir,
        cfg!(windows),
        setup_location().as_deref(),
        cargo_home.as_deref(),
        &script_dirs,
        siblings,
    ))
}

// ------------------------------------------------------------------ network
