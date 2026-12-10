//! The compile cache (DESIGN section 16, CF-28): the key of a rustc invocation,
//! the entries and their encrypted store.
//!
//! An entry is what a successful, remote-eligible rustc run produced: its
//! output files, the lines it printed and nothing else. The key says
//! everything the output can depend on (see [`cache_key`]); the store keeps
//! the files in a [`BlobStore`] of its own, encrypted with a key derived from
//! the farm's cache secret, so any farm member can read an entry that another
//! member wrote.

use crate::cas::BlobStore;
use crate::proto::{BlobHash, ClientPath, JobSpec, NodeId};
use anyhow::{Context, bail};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

mod key;
mod location;
mod outputs;
pub use key::{cache_key, dep_files, deps_covered, target_is_file};
pub use location::{DiskUsage, LOCATION_FILE, clear, disk_usage, root_dir, try_root_dir};
pub use outputs::local_output_files;

/// Bump when the key recipe or the entry layout changes: every older entry is
/// then simply never found.
// Older entries may have been admitted before the wrapper established
// environment coverage for this invocation. Do not share their key space.
pub const CACHE_FORMAT: u32 = 4;
/// An entry with more output bytes than this is not stored.
pub const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
/// One output file of an entry, at most: the size a replay can carry (a blob
/// is reassembled up to [`crate::cas::MAX_BLOB_BYTES`]). Refusing here what
/// could never be replayed keeps the store free of dead entries.
pub const MAX_ENTRY_FILE_BYTES: u64 = crate::cas::MAX_BLOB_BYTES;
/// Output files per entry.
pub const MAX_ENTRY_FILES: usize = 64;
/// What the wrapper may capture of rustc's printed lines, and an entry keeps.
pub const MAX_LINES_BYTES: usize = 8 * 1024 * 1024;
/// The entry index (not the blobs) is kept below this many bytes.
const MAX_INDEX_BYTES: u64 = 512 * 1024 * 1024;
const ENTRY_MAGIC: &[u8; 4] = b"CFE1";
const NONCE_LEN: usize = 24;
/// Blobs of the cache belong to the farm, not to a submitter.
const FARM_OWNER: NodeId = NodeId([0xCC; 16]);

/// 32-byte BLAKE3 digest naming one invocation.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey(pub [u8; 32]);

impl CacheKey {
    pub fn to_hex(&self) -> String {
        data_encoding::HEXLOWER.encode(&self.0)
    }
}

impl std::fmt::Debug for CacheKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CacheKey({})", &self.to_hex()[..16])
    }
}

// -------------------------------------------------------- entries and store

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct EntryOutput {
    pub path: ClientPath,
    pub hash: BlobHash,
    pub size: u64,
}

/// One cached result. Encrypted on disk with the farm's cache key; the key it
/// was stored under is authenticated with it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Entry {
    pub format: u32,
    pub key: [u8; 32],
    pub crate_name: String,
    pub created: u64,
    /// Bindings of the producer, for verified text/output relocation on replay.
    pub cache_paths: Vec<(ClientPath, ClientPath)>,
    /// Output files in the order they are replayed.
    pub outputs: Vec<EntryOutput>,
    /// What rustc printed, in order (`true` = stdout).
    pub lines: Vec<(bool, String)>,
}

impl Entry {
    pub fn total_bytes(&self) -> u64 {
        self.outputs.iter().map(|o| o.size).sum()
    }
}

/// What a finished run left behind, ready to become an entry.
#[derive(Clone)]
pub struct Captured {
    pub outputs: Vec<EntryOutput>,
    pub lines: Vec<(bool, String)>,
    /// Content of the `.d` file, for [`deps_covered`].
    pub dep_info: Option<String>,
}

/// A result may be stored only when it is complete and nothing it read lies
/// outside the key.
pub fn entry_from(spec: &JobSpec, key: &CacheKey, c: Captured, now: u64) -> Option<Entry> {
    let total: u64 = c.outputs.iter().map(|o| o.size).sum();
    let line_bytes: usize = c.lines.iter().map(|(_, l)| l.len() + 1).sum();
    if spec.link_profile.is_some()
        || c.outputs.is_empty()
        || c.outputs.len() > MAX_ENTRY_FILES
        || total > MAX_ENTRY_BYTES
        || c.outputs.iter().any(|o| o.size > MAX_ENTRY_FILE_BYTES)
        || line_bytes > MAX_LINES_BYTES
        || target_is_file(&spec.target)
    {
        return None;
    }
    if spec.shared_cache && c.dep_info.as_deref()?.lines().any(|line| {
        let Some(name) = line.strip_prefix("# env-dep:").and_then(|v| v.split('=').next()) else { return false };
        spec.env.iter().any(|(key, value)| key == name && matches!(value, crate::proto::EnvValue::Path(p) if crabfarm_protocol::paths::cache_path(p, &spec.cache_paths, false) != *p))
    }) { return None; }
    if !deps_covered(c.dep_info.as_deref()?, &spec.cwd, &spec.inputs) {
        return None;
    }
    Some(Entry {
        format: CACHE_FORMAT,
        key: key.0,
        crate_name: spec.crate_name.clone(),
        created: now,
        cache_paths: spec.cache_paths.clone(),
        outputs: c.outputs,
        lines: c.lines,
    })
}

/// Read an output file for the cache, refusing one larger than `max` bytes
/// by its size, before any of it is read into memory (a local rustc run can
/// leave an arbitrarily large file). A file that grows while it is read, or
/// is not what its size said, is refused too.
pub fn read_capped(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let len = std::fs::metadata(path).ok()?.len();
    if len > max {
        return None;
    }
    let mut data = Vec::with_capacity(len as usize);
    std::fs::File::open(path)
        .ok()?
        .take(len + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() as u64 == len).then_some(data)
}

/// The key under which entries and blobs are encrypted, derived from the
/// farm secret the CA handed out.
pub fn storage_key(farm_secret: &[u8; 32]) -> [u8; 32] {
    blake3::derive_key("crabfarm compile cache storage v1", farm_secret)
}

pub struct Ccache {
    root: PathBuf,
    blobs: BlobStore,
    key: [u8; 32],
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Ccache {
    pub fn open(data_dir: &Path, farm_secret: &[u8; 32], max_gb: u64) -> anyhow::Result<Ccache> {
        let root = try_root_dir(data_dir)?;
        std::fs::create_dir_all(root.join("entries")).context("create cache entry directory")?;
        Ok(Ccache {
            blobs: BlobStore::open(&root.join("blobs"), max_gb.saturating_mul(1 << 30))?,
            key: storage_key(farm_secret),
            root,
        })
    }

    fn entry_path(&self, key: &CacheKey) -> PathBuf {
        let hex = key.to_hex();
        self.root.join("entries").join(&hex[..2]).join(hex)
    }

    /// Keep one output file (plaintext, verified against `hash` by the store).
    pub fn put_blob(&self, hash: &BlobHash, data: &[u8]) -> anyhow::Result<()> {
        self.blobs.put(FARM_OWNER, &self.key, hash, data)
    }

    /// Delete the entry under `key` (its blobs stay for other entries and age
    /// out). Used when the wrapper refused a replay of it: whatever made the
    /// result unfit then (a variable the crate reads) must not serve it again.
    pub fn remove(&self, key: &CacheKey) -> bool {
        std::fs::remove_file(self.entry_path(key)).is_ok()
    }

    /// Write the entry index atomically.
    pub fn store(&self, key: &CacheKey, entry: &Entry) -> anyhow::Result<()> {
        if entry.key != key.0 {
            bail!("entry does not belong to this key");
        }
        let plain = postcard::to_stdvec(entry).context("encode cache entry")?;
        let mut nonce = [0u8; NONCE_LEN];
        rand::fill(&mut nonce[..]);
        let ct = XChaCha20Poly1305::new((&self.key).into())
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &plain,
                    aad: &aad(key),
                },
            )
            .map_err(|_| anyhow::anyhow!("encrypt cache entry"))?;
        let path = self.entry_path(key);
        let parent = path.parent().context("entry path has no parent")?;
        std::fs::create_dir_all(parent)?;
        let mut tag = [0u8; 8];
        rand::fill(&mut tag[..]);
        let tmp = parent.join(format!(".tmp-{}", data_encoding::HEXLOWER.encode(&tag)));
        let mut file = Vec::with_capacity(ENTRY_MAGIC.len() + NONCE_LEN + ct.len());
        file.extend_from_slice(ENTRY_MAGIC);
        file.extend_from_slice(&nonce);
        file.extend_from_slice(&ct);
        if let Err(e) = std::fs::write(&tmp, &file) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e).context("write cache entry");
        }
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e).context("store cache entry");
        }
        Ok(())
    }

    /// The entry for `key`, when it is there, authentic, of this format and
    /// every one of its blobs is still in the store. A broken entry is deleted.
    pub fn lookup(&self, key: &CacheKey) -> Option<Entry> {
        let path = self.entry_path(key);
        let raw = std::fs::read(&path).ok()?;
        let entry = self.open_entry(key, &raw);
        let ok = entry.as_ref().filter(|e| {
            e.outputs
                .iter()
                .all(|o| self.blobs.has(FARM_OWNER, &o.hash))
        });
        if ok.is_none() {
            remove_if_unchanged(&path, &raw);
            return None;
        }
        // Recently used: the index is evicted by age too.
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
        entry
    }

    fn open_entry(&self, key: &CacheKey, raw: &[u8]) -> Option<Entry> {
        if raw.len() < ENTRY_MAGIC.len() + NONCE_LEN || &raw[..ENTRY_MAGIC.len()] != ENTRY_MAGIC {
            return None;
        }
        let (nonce, ct) = raw[ENTRY_MAGIC.len()..].split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().ok()?;
        let plain = XChaCha20Poly1305::new((&self.key).into())
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: ct,
                    aad: &aad(key),
                },
            )
            .ok()?;
        let e: Entry = postcard::from_bytes(&plain).ok()?;
        (e.format == CACHE_FORMAT && e.key == key.0).then_some(e)
    }

    /// Every output file of `entry`, authenticated and with the size and hash
    /// the entry promises. All or an error: a cached result is used whole or
    /// not at all.
    pub fn load(&self, entry: &Entry) -> anyhow::Result<Vec<Vec<u8>>> {
        let mut out = Vec::with_capacity(entry.outputs.len());
        for o in &entry.outputs {
            let data = self.blobs.get(FARM_OWNER, &self.key, &o.hash)?;
            if data.len() as u64 != o.size {
                bail!("cached file has the wrong size");
            }
            out.push(data);
        }
        Ok(out)
    }

    /// Delete `entry` (its blobs stay for other entries and age out), but
    /// only while the file under its key still holds exactly that entry: a
    /// concurrent `store` of a fresh result must survive.
    pub fn forget(&self, key: &CacheKey, entry: &Entry) {
        self.forget_current(key, entry);
    }

    /// Remove precisely the entry inspected by the caller, retaining replacements.
    pub fn forget_current(&self, key: &CacheKey, entry: &Entry) -> bool {
        let path = self.entry_path(key);
        let Ok(raw) = std::fs::read(&path) else {
            return false;
        };
        if self.open_entry(key, &raw).as_ref() == Some(entry) {
            return remove_if_unchanged(&path, &raw);
        }
        false
    }

    /// Least-recently-used eviction of the blobs (the size limit) and of the
    /// index.
    pub fn evict(&self) -> anyhow::Result<u64> {
        self.evict_to(self.blobs.max_bytes)
    }

    /// Evict using a runtime blob limit, keeping the existing cache and keys.
    pub fn evict_to(&self, max_bytes: u64) -> anyhow::Result<u64> {
        self.evict_to_with_age(max_bytes, None)
    }

    /// Apply size and optional unused-age limits to compiled results.
    pub fn evict_to_with_age(
        &self,
        max_bytes: u64,
        max_age: Option<std::time::Duration>,
    ) -> anyhow::Result<u64> {
        let freed = self.blobs.evict_to_with_age(max_bytes, max_age)?;
        let now = SystemTime::now();
        let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        let mut total = 0u64;
        for f in walkdir::WalkDir::new(self.root.join("entries"))
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            let Ok(md) = f.metadata() else { continue };
            total += md.len();
            files.push((
                md.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                md.len(),
                f.into_path(),
            ));
        }
        files.sort_by_key(|(t, _, _)| *t);
        for (mtime, len, path) in files {
            let expired = max_age.is_some_and(|age| {
                now.duration_since(mtime)
                    .is_ok_and(|elapsed| elapsed >= age)
            });
            if total <= MAX_INDEX_BYTES && !expired {
                continue;
            }
            if std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .is_ok_and(|current| current != mtime)
            {
                continue;
            }
            if std::fs::remove_file(path).is_ok() {
                total -= len;
            }
        }
        Ok(freed)
    }

    pub fn now() -> u64 {
        unix_now()
    }
}

/// Delete the file at `path` only if it still holds `raw`, the bytes that were
/// judged broken. A `store` renames a new file over the path at any time; a
/// plain `remove_file` after the judgement could delete that fresh entry. The
/// file is taken out of the way by an atomic rename first, compared, and put
/// back (without replacing anything that was stored meanwhile) when it turns
/// out to be a different file.
fn remove_if_unchanged(path: &Path, raw: &[u8]) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let mut tag = [0u8; 8];
    rand::fill(&mut tag[..]);
    let taken = parent.join(format!(
        ".tmp-gone-{}",
        data_encoding::HEXLOWER.encode(&tag)
    ));
    if std::fs::rename(path, &taken).is_err() {
        return false;
    }
    if std::fs::read(&taken).is_ok_and(|now| now == raw) {
        let _ = std::fs::remove_file(&taken);
        return true;
    }
    // A newer entry: back to its place unless an even newer one is there.
    let _ = std::fs::hard_link(&taken, path);
    let _ = std::fs::remove_file(&taken);
    false
}

fn aad(key: &CacheKey) -> Vec<u8> {
    let mut v = ENTRY_MAGIC.to_vec();
    v.extend_from_slice(&key.0);
    v
}

#[cfg(test)]
use crate::proto::{Arg, EnvValue, InputFile, PathStyle};
#[cfg(test)]
mod tests;
