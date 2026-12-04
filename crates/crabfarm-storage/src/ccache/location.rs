//! Cache location resolution, disk accounting and explicit clearing.

use anyhow::Context;
use std::path::{Path, PathBuf};

/// What is on disk (no key needed to count it).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct DiskUsage {
    pub entries: u64,
    pub blobs: u64,
    pub bytes: u64,
}

/// Owner-only location setting written atomically by local administration.
pub const LOCATION_FILE: &str = "cache-location";

/// Resolve the active location, refusing malformed settings before any mutation.
pub fn try_root_dir(data_dir: &Path) -> anyhow::Result<PathBuf> {
    match std::fs::read_to_string(data_dir.join(LOCATION_FILE)) {
        Ok(text) => {
            let path = PathBuf::from(text);
            anyhow::ensure!(path.is_absolute(), "cache location must be absolute");
            Ok(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(std::path::absolute(data_dir.join("ccache"))?)
        }
        Err(error) => Err(error).context("read cache location"),
    }
}

/// Best-effort path for legacy callers. Opening and clearing use the strict resolver.
pub fn root_dir(data_dir: &Path) -> PathBuf {
    try_root_dir(data_dir).unwrap_or_else(|_| data_dir.join("ccache"))
}

/// Count what the cache holds in `data_dir`.
pub fn disk_usage(data_dir: &Path) -> DiskUsage {
    let Ok(root) = try_root_dir(data_dir) else {
        return DiskUsage::default();
    };
    let mut u = DiskUsage::default();
    for (sub, is_entry) in [("entries", true), ("blobs", false)] {
        for f in walkdir::WalkDir::new(root.join(sub))
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            if f.file_name().to_string_lossy().starts_with(".tmp-") {
                continue;
            }
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            u.bytes += len;
            if is_entry {
                u.entries += 1;
            } else {
                u.blobs += 1;
            }
        }
    }
    u
}

/// Delete everything the cache holds in `data_dir`. Returns what was removed.
pub fn clear(data_dir: &Path) -> anyhow::Result<DiskUsage> {
    let root = try_root_dir(data_dir)?;
    let before = disk_usage(data_dir);
    for sub in ["entries", "blobs"] {
        let d = root.join(sub);
        match std::fs::remove_dir_all(&d) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("remove {}", d.display())),
        }
    }
    Ok(before)
}
