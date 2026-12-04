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
use crate::proto::{Arg, BlobHash, ClientPath, EnvValue, InputFile, JobSpec, NodeId, PathStyle};
use anyhow::{Context, bail};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Bump when the key recipe or the entry layout changes: every older entry is
/// then simply never found.
pub const CACHE_FORMAT: u32 = 2;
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

// ------------------------------------------------------------------ the key

/// Length-prefixed, tagged fields: no two different field lists can encode
/// to the same byte string.
struct Enc(blake3::Hasher);

impl Enc {
    fn bytes(&mut self, tag: u8, b: &[u8]) {
        self.0.update(&[tag]);
        self.0.update(&(b.len() as u64).to_le_bytes());
        self.0.update(b);
    }
    fn str(&mut self, tag: u8, s: &str) {
        self.bytes(tag, s.as_bytes());
    }
    fn num(&mut self, tag: u8, n: u64) {
        self.0.update(&[tag]);
        self.0.update(&n.to_le_bytes());
    }
    fn path(&mut self, tag: u8, p: &ClientPath) {
        self.0.update(&[tag]);
        self.0.update(&[match p.style {
            PathStyle::Windows => 1,
            PathStyle::Posix => 2,
        }]);
        self.str(tag, &p.path);
    }
}

/// The cache key of a job, from its spec with `inputs` filled in.
///
/// Why this is complete for rustc: the files rustc writes and the lines it
/// prints are a function of (1) the compiler, (2) its argument list, (3) the
/// environment variables it reads, (4) the files it reads and (5) the working
/// directory its relative paths are taken from. (1) is the release and commit
/// hash of the compiler plus the host it runs on and the target; (2) is the
/// rendered argument list with the CLIENT paths cargo passed; (3) is the
/// forwarded environment (cargo's variables, `forward_env`, build-script
/// `rustc-env`), names and values, and the variables `env!` reads that are
/// not in it are caught separately (the wrapper checks the dep-info of every
/// result, section 16); (4) is the hash of every input file (package
/// directory, `OUT_DIR`, the whole `--extern` closure, native libraries), and
/// files read from anywhere else keep an entry from being stored at all
/// ([`deps_covered`]); (5) is `cwd`.
///
/// Deliberately NOT part of it: the job id, `no_retain` and the machine that
/// ran the job (the farm treats every peer's result as equal to a local one),
/// and `needs_host` and `dirs`, which are derived from what is in.
pub fn cache_key(spec: &JobSpec) -> CacheKey {
    let mut e = Enc(blake3::Hasher::new_derive_key("crabfarm compile cache key"));
    e.num(1, CACHE_FORMAT as u64);
    e.str(2, env!("CARGO_PKG_VERSION_MAJOR"));
    e.str(3, &spec.toolchain.release);
    e.str(4, &spec.toolchain.commit_hash);
    e.str(5, &spec.toolchain.host);
    e.str(6, &spec.target);
    e.path(7, &spec.cwd);
    e.num(8, spec.args.len() as u64);
    for a in &spec.args {
        match a {
            Arg::Plain(s) => e.str(10, s),
            Arg::Path(p) => e.path(11, p),
            Arg::PrefixedPath { prefix, path } => {
                e.str(12, prefix);
                e.path(13, path);
            }
            Arg::RemapFrom { from, to } => {
                e.path(14, from);
                e.str(15, to);
            }
        }
    }
    let mut env: Vec<&(String, EnvValue)> = spec.env.iter().collect();
    env.sort_by(|a, b| a.0.cmp(&b.0));
    e.num(20, env.len() as u64);
    for (name, value) in env {
        e.str(21, name);
        match value {
            EnvValue::Plain(v) => e.str(22, v),
            EnvValue::Path(p) => e.path(23, p),
        }
    }
    let mut inputs: Vec<&InputFile> = spec.inputs.iter().collect();
    inputs.sort_by(|a, b| a.path.cmp(&b.path));
    e.num(30, inputs.len() as u64);
    for i in inputs {
        e.path(31, &i.path);
        e.bytes(32, &i.hash.0);
        e.num(33, u64::from(i.executable));
    }
    CacheKey(*e.0.finalize().as_bytes())
}

/// `--target` is a path to a target specification: its content is an input
/// the key does not see.
pub fn target_is_file(target: &str) -> bool {
    target.ends_with(".json") || target.contains('/') || target.contains('\\')
}

// ----------------------------------------------------------- dep-info check

/// The files a dep-info (`.d`) lists as read: its `path:` lines without
/// dependencies (rustc writes one for every file after the first rule).
pub fn dep_files(dep_info: &str) -> Vec<String> {
    dep_info
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.starts_with('#') && l.ends_with(':') && l.len() > 1)
        .map(|l| l[..l.len() - 1].replace("\\ ", " "))
        .collect()
}

/// True when rustc read nothing the key does not cover: the dep-info names at
/// least one file and every file is one of the job's inputs. This is what
/// keeps `include_str!("../../elsewhere")` (and a primary input outside the
/// package directory) out of the cache: such a file is not in `inputs`, so a
/// change to it would not change the key.
pub fn deps_covered(dep_info: &str, cwd: &ClientPath, inputs: &[InputFile]) -> bool {
    let files = dep_files(dep_info);
    if files.is_empty() {
        return false;
    }
    let fold = |p: &ClientPath| match p.style {
        PathStyle::Windows => p.path.to_lowercase(),
        PathStyle::Posix => p.path.clone(),
    };
    let known: std::collections::HashSet<String> = inputs.iter().map(|i| fold(&i.path)).collect();
    let sep = match cwd.style {
        PathStyle::Windows => '\\',
        PathStyle::Posix => '/',
    };
    files.iter().all(|f| {
        let abs = ClientPath::parse(cwd.style, f)
            .or_else(|| ClientPath::parse(cwd.style, &format!("{}{sep}{f}", cwd.path)));
        abs.is_some_and(|p| known.contains(&fold(&p)))
    })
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
    if c.outputs.is_empty()
        || c.outputs.len() > MAX_ENTRY_FILES
        || total > MAX_ENTRY_BYTES
        || c.outputs.iter().any(|o| o.size > MAX_ENTRY_FILE_BYTES)
        || line_bytes > MAX_LINES_BYTES
        || target_is_file(&spec.target)
    {
        return None;
    }
    if !deps_covered(c.dep_info.as_deref()?, &spec.cwd, &spec.inputs) {
        return None;
    }
    Some(Entry {
        format: CACHE_FORMAT,
        key: key.0,
        crate_name: spec.crate_name.clone(),
        created: now,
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
        let path = self.entry_path(key);
        let Ok(raw) = std::fs::read(&path) else {
            return;
        };
        if self.open_entry(key, &raw).as_ref() == Some(entry) {
            remove_if_unchanged(&path, &raw);
        }
    }

    /// Least-recently-used eviction of the blobs (the size limit) and of the
    /// index.
    pub fn evict(&self) -> anyhow::Result<u64> {
        let freed = self.blobs.evict()?;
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
        for (_, len, path) in files {
            if total <= MAX_INDEX_BYTES {
                break;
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
fn remove_if_unchanged(path: &Path, raw: &[u8]) {
    let Some(parent) = path.parent() else { return };
    let mut tag = [0u8; 8];
    rand::fill(&mut tag[..]);
    let taken = parent.join(format!(
        ".tmp-gone-{}",
        data_encoding::HEXLOWER.encode(&tag)
    ));
    if std::fs::rename(path, &taken).is_err() {
        return;
    }
    if std::fs::read(&taken).is_ok_and(|now| now == raw) {
        let _ = std::fs::remove_file(&taken);
        return;
    }
    // A newer entry: back to its place unless an even newer one is there.
    let _ = std::fs::hard_link(&taken, path);
    let _ = std::fs::remove_file(&taken);
}

fn aad(key: &CacheKey) -> Vec<u8> {
    let mut v = ENTRY_MAGIC.to_vec();
    v.extend_from_slice(&key.0);
    v
}

// ----------------------------------------------------------- local outputs

/// Files a local run leaves that no later build reads and an entry does not
/// hold (DESIGN section 16): debug symbols and the import library of a
/// proc-macro DLL.
fn is_unreplayed_output(name: &str) -> bool {
    [".pdb", ".dll.lib", ".exp"]
        .iter()
        .any(|ext| name.ends_with(ext))
}

/// Slack for file systems whose timestamps are coarse or whose clock reads a
/// little behind the system clock.
const MTIME_SLACK: std::time::Duration = std::time::Duration::from_secs(2);

/// The files a local rustc run (started at `started`) left in `out_dir` for
/// this invocation: every file named `<crate><extra-filename>.*` or
/// `lib<crate><extra-filename>.*` (rlib, rmeta, `.d`, a proc-macro library),
/// written during THIS run: a file with an older modification time is a
/// leftover of an earlier invocation of the unit (another emit set, say) and
/// is not part of this result. `.pdb`, `.dll.lib` and `.exp` files are left
/// out (nothing reads them from a cache entry). Cargo's `-C extra-filename`
/// carries a hash that is unique to the unit, which is what makes this exact
/// in a directory shared by every crate; without it the set cannot be told
/// apart and `None` is returned. `None` too when a file the invocation
/// announced is missing or the dep-info is.
pub fn local_output_files(
    spec: &JobSpec,
    produces: &[ClientPath],
    extra_filename: &str,
    started: SystemTime,
) -> Option<Vec<ClientPath>> {
    if extra_filename.is_empty() {
        return None;
    }
    let dir = spec.out_dir.to_local();
    let stems = [
        format!("lib{}{}.", spec.crate_name, extra_filename),
        format!("{}{}.", spec.crate_name, extra_filename),
    ];
    let mut found: Vec<ClientPath> = Vec::new();
    for entry in std::fs::read_dir(&dir).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        if !stems.iter().any(|s| name.starts_with(s.as_str()))
            || is_unreplayed_output(name)
            || !entry.file_type().ok()?.is_file()
        {
            continue;
        }
        let written = entry.metadata().ok()?.modified().ok()?;
        if written + MTIME_SLACK < started {
            continue;
        }
        found.push(ClientPath::from_local(&entry.path(), Path::new("."))?);
    }
    found.sort();
    let dep = format!("{}{}.d", spec.crate_name, extra_filename);
    let has_dep = found.iter().any(|p| p.path.ends_with(&dep));
    let has_products = produces.iter().all(|p| found.contains(p));
    (has_dep && has_products && !found.is_empty() && found.len() <= MAX_ENTRY_FILES)
        .then_some(found)
}

#[cfg(test)]
mod tests;
