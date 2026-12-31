//! Read-only discovery and opt-in maintenance pinning for Node.js repository esbuild binaries.

use crabfarm_compiler::esbuild::{TrustedTool, identify};
use crabfarm_platform::config::{Config, EsbuildToolConfig};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoEsbuildStatus {
    /// A matching pinned entry exists in config.toml.
    Pinned { version: String },
    /// A host-native esbuild binary exists in `node_modules/@esbuild/...` but is not pinned yet.
    Unpinned { path: PathBuf },
}

pub(super) fn candidate_relatives() -> &'static [&'static str] {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        &["node_modules/@esbuild/win32-x64/esbuild.exe"]
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        &["node_modules/@esbuild/win32-arm64/esbuild.exe"]
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        &["node_modules/@esbuild/darwin-arm64/bin/esbuild"]
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        &["node_modules/@esbuild/darwin-x64/bin/esbuild"]
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        &["node_modules/@esbuild/linux-x64/bin/esbuild"]
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        &["node_modules/@esbuild/linux-arm64/bin/esbuild"]
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        &[]
    }
}

/// Locate a host-native esbuild binary installed under a Node.js repository's `node_modules`.
/// Never executes any binary or wrapper script.
pub fn discover_repo_esbuild(repo: &Path) -> Option<PathBuf> {
    if !repo.join("package.json").is_file() {
        return None;
    }
    for rel in candidate_relatives() {
        let candidate = repo.join(rel);
        if candidate.is_file() {
            return std::path::absolute(candidate).ok();
        }
    }
    None
}

fn same_canonical_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

/// Read-only check comparing the repository's native esbuild binary against saved pins.
pub fn inspect_repo_esbuild(cfg: &Config, repo: &Path) -> Option<RepoEsbuildStatus> {
    let found = discover_repo_esbuild(repo)?;
    if let Some(entry) = cfg
        .esbuild_tools
        .iter()
        .find(|entry| same_canonical_path(&entry.path, &found))
    {
        return Some(RepoEsbuildStatus::Pinned {
            version: entry.version.clone(),
        });
    }
    Some(RepoEsbuildStatus::Unpinned { path: found })
}

/// Explicit maintenance action: pin the repository's installed native esbuild binary
/// into `config.toml` and live-reload the running node. Returns `Ok(true)` if updated.
pub(super) fn pin_repo_esbuild(data_dir: &Path, repo: &Path) -> anyhow::Result<bool> {
    let Some(found) = discover_repo_esbuild(repo) else {
        return Ok(false);
    };
    let cfg = Config::load(data_dir).unwrap_or_default();
    if let Some(existing) = cfg
        .esbuild_tools
        .iter()
        .find(|entry| same_canonical_path(&entry.path, &found))
        && TrustedTool::new(&existing.path, &existing.version, &existing.blake3)
            .and_then(|tool| tool.verify())
            .is_ok()
    {
        return Ok(false);
    }
    let id = identify(&found)?;
    crate::settings::save_esbuild_tool(
        data_dir,
        &EsbuildToolConfig {
            path: found,
            version: id.version,
            blake3: id.blake3,
        },
    )?;
    crate::settings::apply(data_dir)?;
    Ok(true)
}
