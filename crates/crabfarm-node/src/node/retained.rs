//! Private Remote Build storage. A workspace lease covers transfer, publication,
//! the entire Cargo process tree and artifact delivery. Eviction uses the same lease.
use super::{Node, lock};
use crate::{proto::*, secfile};
use anyhow::{Context, Result, ensure};
use crabfarm_compiler::remote_workspace::{self as ws, Snapshot};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, SystemTime},
};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Default)]
pub(super) struct Leases(Mutex<HashMap<PathBuf, Weak<AsyncMutex<()>>>>);

impl Leases {
    pub(super) fn get(&self, path: &Path) -> Arc<AsyncMutex<()>> {
        let mut entries = lock(&self.0);
        entries.retain(|_, weak| weak.strong_count() > 0);
        if let Some(mutex) = entries.get(path).and_then(Weak::upgrade) {
            return mutex;
        }
        let mutex = Arc::new(AsyncMutex::new(()));
        entries.insert(path.into(), Arc::downgrade(&mutex));
        mutex
    }
}

pub(super) fn store(home: &Path) -> PathBuf {
    home.join("remote-workspaces")
}

pub(super) fn workspace(home: &Path, client: NodeId, tree: BlobHash, env: BlobHash) -> PathBuf {
    let mut key = Vec::from(client.0);
    key.extend(tree.0);
    key.extend(env.0);
    store(home).join(BlobHash::of(&key).to_hex())
}

fn private_dir(path: &Path) -> Result<()> {
    match secfile::create_private_dir(path) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(ws::plain(path)?.is_dir(), "invalid retained directory")
        }
        result => result?,
    }
    Ok(())
}

pub(super) type Manifest = Vec<(String, BlobHash, u32)>;

/// Validate the cumulative *expanded* size before reading even a cached blob.
pub(super) fn sizes(files: &Manifest) -> Result<BTreeMap<BlobHash, u32>> {
    ensure!(
        files.len() <= REMOTE_BUILD_MAX_FILES,
        "too many manifest entries"
    );
    let mut sizes = BTreeMap::new();
    let mut paths = HashSet::new();
    let mut total = 0;
    for (path, hash, size) in files {
        ensure!(
            ws::relative(path) && paths.insert(path.to_ascii_lowercase()),
            "invalid or duplicate manifest path"
        );
        ensure!(
            (*size as usize) <= REMOTE_BUILD_MAX_FILE,
            "oversized source blob"
        );
        total += *size as usize;
        ensure!(total <= REMOTE_BUILD_MAX_BYTES, "oversized snapshot");
        ensure!(
            sizes.insert(*hash, *size).is_none_or(|old| old == *size),
            "inconsistent blob size"
        );
    }
    Ok(sizes)
}

pub(super) fn cached(
    job: &Path,
    sizes: &BTreeMap<BlobHash, u32>,
) -> Result<HashMap<BlobHash, Vec<u8>>> {
    private_dir(job.parent().context("retained store")?)?;
    private_dir(job)?;
    let blobs = job.join("blobs");
    private_dir(&blobs)?;
    let mut known = HashMap::new();
    for (hash, size) in sizes {
        if let Ok(bytes) = ws::bounded_read(&blobs, &hash.to_hex(), ws::FileKind::ApprovedInput)
            && bytes.len() == *size as usize
            && BlobHash::of(&bytes) == *hash
        {
            known.insert(*hash, bytes);
        }
    }
    Ok(known)
}

fn remove_dir(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => Ok(result?),
    }
}

/// Only Run can reach this point. Never patch the live source tree. Preserve
/// unchanged file mtimes (Cargo fingerprints) but never hard-link writable input.
pub(super) fn apply(
    job: &Path,
    snapshot: Snapshot,
    received: HashMap<BlobHash, Vec<u8>>,
) -> Result<()> {
    let root = job.join("workspace");
    let old = job.join("old");
    let stage = job.join("incoming");
    if old.try_exists()? && !root.try_exists()? {
        fs::rename(&old, &root)?;
    }
    remove_dir(&old)?;
    remove_dir(&stage)?;
    fs::create_dir(&stage)?;
    for (path, contents) in &snapshot.files {
        let dest = stage.join(path);
        fs::create_dir_all(dest.parent().context("snapshot destination")?)?;
        let mut f = secfile::create_new_private(&dest)?;
        f.write_all(contents)?;
        if ws::bounded_read(&root, path, ws::FileKind::ApprovedInput)
            .ok()
            .as_ref()
            == Some(contents)
        {
            f.set_modified(ws::plain(&root.join(path))?.modified()?)?;
        }
    }
    // Keep only hashes in the current manifest. Each blob is reverified on read;
    // neither a torn cache write nor build-script edits can become a cache hit.
    let blobs = job.join("blobs");
    let wanted: HashSet<_> = snapshot
        .files
        .values()
        .map(|bytes| BlobHash::of(bytes).to_hex())
        .collect();
    for entry in fs::read_dir(&blobs)? {
        let entry = entry?;
        if !wanted.contains(entry.file_name().to_string_lossy().as_ref()) {
            fs::remove_file(entry.path())?;
        }
    }
    for (hash, bytes) in received {
        secfile::write_private(&blobs.join(hash.to_hex()), &bytes)?;
    }
    // Cargo may not track previously absent optional inputs (including files
    // discovered by build scripts). An add/delete/rename must not replay an
    // output fingerprint made under a different file set. Record the names
    // only after publication, so a crash cannot bless a stale target.
    let names = postcard::to_stdvec(&snapshot.files.keys().collect::<Vec<_>>())?;
    if fs::read(job.join("paths")).ok().as_ref() != Some(&names) {
        remove_dir(&job.join("output"))?;
    }
    if root.try_exists()? {
        fs::rename(&root, &old)?;
    }
    if let Err(e) = fs::rename(&stage, &root) {
        if old.try_exists()? {
            fs::rename(old, root)?;
        }
        return Err(e.into());
    }
    remove_dir(&old)?;
    secfile::write_private(&job.join("paths"), &names)?;
    fs::write(job.join("last-use"), [])?;
    Ok(())
}

impl Node {
    pub(super) fn retained_limit(&self) -> u64 {
        let settings = self.settings();
        if self.cfg.remote_build
            && self.cfg.remote_build_retain
            && settings.retain_blobs
            && settings.cache_worktrees
        {
            settings.cache_max_gb.min(4) << 30
        } else {
            0
        }
    }

    pub(super) fn prune_retained(&self) -> Result<()> {
        let base = store(&self.data_dir.canonicalize()?);
        self.workspace_leases.prune(&base, self.retained_limit())
    }
}

impl Leases {
    fn prune(&self, base: &Path, mut remaining: u64) -> Result<()> {
        if !base.try_exists()? {
            return Ok(());
        }
        ensure!(ws::plain(base)?.is_dir(), "invalid retained store");
        let mut entries = Vec::new();
        for entry in fs::read_dir(base)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let path = entry.path();
            let used = fs::symlink_metadata(path.join("last-use"))
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            entries.push((used, path));
        }
        entries.sort_unstable_by(|a, b| b.cmp(a));
        let max_age = Duration::from_secs(3 * 86400);
        for (index, (used, path)) in entries.into_iter().enumerate() {
            let Ok(_guard) = self.get(&path).try_lock_owned() else {
                continue;
            };
            // A session may have published after enumeration. Recheck under its lease.
            let current = fs::symlink_metadata(path.join("last-use"))
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if used != current {
                continue;
            }
            if remaining > 0 && index < 16 && used.elapsed().unwrap_or_default() <= max_age {
                let mut size = 0u64;
                for file in walkdir::WalkDir::new(&path).follow_root_links(false) {
                    let file = file?;
                    size = size.saturating_add(file.metadata()?.len());
                    if size > remaining {
                        break;
                    }
                }
                if size <= remaining {
                    remaining -= size;
                    continue;
                }
            }
            remove_dir(&path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
