//! Installed toolchain discovery and on-disk query cache.

use super::process::run_capture;
use super::{Installed, QUERY_TIMEOUT, query};
use crate::proto::ToolchainId;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

// ---- scanning and the on-disk cache ----

#[derive(Serialize, Deserialize, Default)]
struct CacheFile {
    #[serde(default)]
    toolchain: Vec<CacheEntry>,
}

#[derive(Serialize, Deserialize, Clone)]
struct CacheEntry {
    name: String,
    /// Stamp of the toolchain directory (see `stamp`).
    stamp: String,
    release: String,
    commit_hash: String,
    commit_date: String,
    host: String,
    targets: Vec<String>,
}

fn rustup_home() -> anyhow::Result<PathBuf> {
    if let Some(p) = std::env::var_os("RUSTUP_HOME")
        && !p.is_empty()
    {
        return Ok(PathBuf::from(p));
    }
    let base = directories::BaseDirs::new().context("no home directory")?;
    Ok(base.home_dir().join(".rustup"))
}

fn mtime_nanos(p: &Path) -> u128 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Cache key of a toolchain. The brief keys on the toolchain dir mtime; that
/// does not change when `rustup target add` creates `lib/rustlib/<triple>`, so
/// the mtime of `lib/rustlib` is part of the stamp too (otherwise the cached
/// target list would go stale).
fn stamp(dir: &Path) -> String {
    format!(
        "{}:{}",
        mtime_nanos(dir),
        mtime_nanos(&dir.join("lib").join("rustlib"))
    )
}

fn parse_toolchain_list(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.split_whitespace().next())
        // `rustup toolchain list` prints a sentence when nothing is installed.
        .filter(|n| !n.eq_ignore_ascii_case("no") && !n.contains(':'))
        .map(str::to_string)
        .collect()
}

#[cfg(any(test, target_os = "macos"))]
fn macos_rustup(cargo_home: Option<&Path>) -> PathBuf {
    cargo_home
        .map(|home| home.join("bin/rustup"))
        .filter(|exe| exe.is_file())
        .unwrap_or_else(|| PathBuf::from("rustup"))
}

pub(super) fn rustup_command() -> Command {
    #[cfg(target_os = "macos")]
    {
        // LaunchAgents start without the login shell's PATH. Find the
        // standard per-user install while honoring an explicit CARGO_HOME.
        let cargo_home = std::env::var_os("CARGO_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".cargo")));
        Command::new(macos_rustup(cargo_home.as_deref()))
    }
    #[cfg(not(target_os = "macos"))]
    Command::new("rustup")
}

pub(super) fn scan_installed(data_dir: &Path) -> anyhow::Result<Vec<Installed>> {
    let mut cmd = rustup_command();
    cmd.args(["toolchain", "list"]);
    let list = run_capture(cmd, QUERY_TIMEOUT).context("rustup toolchain list")?;
    let names = parse_toolchain_list(&list);
    let home = rustup_home()?;

    let cache_path = data_dir.join("toolchains.toml");
    let old: CacheFile = std::fs::read_to_string(&cache_path)
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default();

    let exe = if cfg!(windows) { "rustc.exe" } else { "rustc" };
    let mut out = Vec::new();
    let mut entries = Vec::new();
    for name in names {
        let dir = home.join("toolchains").join(&name);
        let rustc = dir.join("bin").join(exe);
        if !rustc.is_file() {
            continue;
        }
        let st = stamp(&dir);
        let cached = old
            .toolchain
            .iter()
            .find(|e| e.name == name && e.stamp == st)
            .cloned();
        let entry = match cached {
            Some(e) => e,
            None => match fresh_entry(&name, &rustc, st) {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!("toolchain {name} skipped: {e:#}");
                    continue;
                }
            },
        };
        out.push(Installed {
            id: ToolchainId {
                release: entry.release.clone(),
                commit_hash: entry.commit_hash.clone(),
                commit_date: entry.commit_date.clone(),
                host: entry.host.clone(),
            },
            name: name.clone(),
            rustc,
            targets: entry.targets.clone(),
        });
        entries.push(entry);
    }

    // Best effort: a cache that cannot be written only costs time next start.
    if let Ok(text) = toml::to_string(&CacheFile { toolchain: entries }) {
        let tmp = data_dir.join("toolchains.toml.tmp");
        if std::fs::create_dir_all(data_dir).is_ok()
            && std::fs::write(&tmp, text).is_ok()
            && std::fs::rename(&tmp, &cache_path).is_err()
        {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    Ok(out)
}

fn fresh_entry(name: &str, rustc: &Path, stamp: String) -> anyhow::Result<CacheEntry> {
    let id = query(rustc)?;
    let mut cmd = rustup_command();
    cmd.args(["target", "list", "--installed", "--toolchain", name]);
    let list = run_capture(cmd, QUERY_TIMEOUT).context("rustup target list")?;
    let targets = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.split_whitespace().next().unwrap_or(l).to_string())
        .collect();
    Ok(CacheEntry {
        name: name.to_string(),
        stamp,
        release: id.release,
        commit_hash: id.commit_hash,
        commit_date: id.commit_date,
        host: id.host,
        targets,
    })
}

#[cfg(test)]
mod tests;
