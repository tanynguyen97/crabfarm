//! Dependency graph of produced libraries (DESIGN section 8, item 3).
//!
//! rustc needs the metadata of indirect dependencies too (found through
//! `-L dependency=`), so a remote job must ship the transitive closure of its
//! `--extern` files. The node learns that closure by recording, for every
//! rustc invocation that goes through the wrapper, which library files it
//! produced and which `--extern` files it read.
//!
//! An entry is *pending* from `begin` (the invocation was submitted) until
//! `finish` (it ended and the files were stamped). Pending entries exist so a
//! pipelined dependent, which starts as soon as the metadata of its
//! dependency is announced, can already find the closure; they expire.

use crate::proto::ClientPath;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// A pending entry older than this is treated as unknown (its producer died).
const PENDING_TTL_SECS: u64 = 30 * 60;
/// Nominal bound; live producers and their dependency closures are protected.
const MAX_ENTRIES: usize = 200_000;
// This is a local cache format, not a wire protocol change.
const FORMAT_HEADER: &[u8] = b"crabfarm-depgraph-v2\0";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    #[serde(skip)]
    generation: u64,
    size: u64,
    mtime_ns: i128,
    externs: Vec<ClientPath>,
    /// Unix seconds of `begin`; set while the producing invocation runs.
    pending_since: Option<u64>,
    /// Captured at completion, never learned from a subsequently changed file.
    content_hash: Option<[u8; 32]>,
    /// Local-only producers need affirmative evidence for each pending product.
    /// The optional stamp is the file that existed before the compiler started.
    #[serde(skip)]
    announced_only: Option<Option<(u64, i128)>>,
}

// Postcard is positional: adding a field cannot deserialize old entries safely.
#[derive(Serialize, Deserialize)]
struct LegacyEntry {
    size: u64,
    mtime_ns: i128,
    externs: Vec<ClientPath>,
    pending_since: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct LegacyDepGraph {
    entries: HashMap<ClientPath, LegacyEntry>,
}

/// Why a closure could not be computed.
#[derive(Debug, PartialEq, Eq)]
pub enum Unknown {
    /// No current record describes how this artifact was produced.
    NotRecorded(ClientPath),
    /// Produced by us, but the file changed on disk since.
    Changed(ClientPath),
}

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unknown::NotRecorded(p) => {
                write!(f, "dependency {} has no current dependency record", p.path)
            }
            Unknown::Changed(p) => write!(f, "dependency {} changed since it was recorded", p.path),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct DepGraph {
    entries: HashMap<ClientPath, Entry>,
    #[serde(skip)]
    dirty: bool,
    #[serde(skip)]
    generation: u64,
    #[serde(skip)]
    revision: u64,
}

/// Completion evidence collected on a blocking worker before taking the graph lock.
pub struct Completion(Vec<(ClientPath, Option<ArtifactStamp>)>);

struct ArtifactStamp {
    size: u64,
    mtime: i128,
    hash: [u8; 32],
}

impl Completion {
    pub fn collect(paths: &[ClientPath]) -> Self {
        Self::collect_bounded(paths, u64::MAX)
    }

    pub fn collect_bounded(paths: &[ClientPath], max_bytes: u64) -> Self {
        Self(
            paths
                .iter()
                .map(|path| {
                    let local = path.to_local();
                    let evidence = stamp(&local).and_then(|(size, mtime)| {
                        if size > max_bytes {
                            return None;
                        }
                        stable_hash(&local, (size, mtime)).map(|hash| ArtifactStamp {
                            size,
                            mtime,
                            hash,
                        })
                    });
                    (path.clone(), evidence)
                })
                .collect(),
        )
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// (size, mtime in ns since the epoch) of a local file.
fn stamp(path: &Path) -> Option<(u64, i128)> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    let ns = match m.modified().ok()?.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    };
    Some((m.len(), ns))
}

/// Stream rather than loading large rlibs into memory. Reject a file that
/// changes while it is being hashed (including a concurrent Cargo timestamp edit).
fn stable_hash(path: &Path, expected: (u64, i128)) -> Option<[u8; 32]> {
    if stamp(path)? != expected {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(&mut file).ok()?;
    (stamp(path)? == expected).then(|| *hasher.finalize().as_bytes())
}

impl Entry {
    fn unchanged(&self, path: &Path) -> bool {
        let Some(current) = stamp(path) else {
            return false;
        };
        if current == (self.size, self.mtime_ns) {
            return true;
        }
        current.0 == self.size
            && self
                .content_hash
                .is_some_and(|hash| stable_hash(path, current) == Some(hash))
    }
}

/// Proc-macro libraries are dynamic libraries; rlib and rmeta are not.
pub use crabfarm_protocol::paths::is_proc_macro_lib;

/// Sibling `.rlib` path for an `.rmeta` file, or `None` for any other path.
fn sibling_rlib(p: &ClientPath) -> Option<ClientPath> {
    let suffix_len = ".rmeta".len();
    if p.path.len() <= suffix_len {
        return None;
    }
    let split = p.path.len() - suffix_len;
    if !p.path.is_char_boundary(split) {
        return None;
    }
    let (stem, ext) = p.path.split_at(split);
    let is_rmeta = match p.style {
        crate::proto::PathStyle::Windows => ext.eq_ignore_ascii_case(".rmeta"),
        crate::proto::PathStyle::Posix => ext == ".rmeta",
    };
    is_rmeta.then(|| ClientPath {
        style: p.style,
        path: format!("{stem}.rlib"),
    })
}

impl DepGraph {
    /// A missing file is an empty graph; a corrupt one too (it is only a cache).
    pub fn load(path: &Path) -> DepGraph {
        std::fs::read(path)
            .ok()
            .and_then(|b| {
                if let Some(payload) = b.strip_prefix(FORMAT_HEADER) {
                    return postcard::from_bytes::<DepGraph>(payload).ok();
                }
                let old = postcard::from_bytes::<LegacyDepGraph>(&b).ok()?;
                Some(DepGraph {
                    entries: old
                        .entries
                        .into_iter()
                        .map(|(p, e)| {
                            (
                                p,
                                Entry {
                                    generation: 0,
                                    size: e.size,
                                    mtime_ns: e.mtime_ns,
                                    externs: e.externs,
                                    pending_since: e.pending_since,
                                    content_hash: None,
                                    announced_only: None,
                                },
                            )
                        })
                        .collect(),
                    dirty: true,
                    generation: 0,
                    revision: 0,
                })
            })
            .unwrap_or_default()
    }

    /// Persist when something changed. Pending entries are not written.
    pub fn save(&mut self, path: &Path) -> anyhow::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let snapshot = DepGraph {
            entries: self
                .entries
                .iter()
                .filter(|(_, e)| e.pending_since.is_none())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            dirty: false,
            generation: 0,
            revision: 0,
        };
        let mut bytes = FORMAT_HEADER.to_vec();
        bytes.extend(postcard::to_stdvec(&snapshot)?);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }

    pub fn persistence_snapshot(&self) -> Option<(u64, Self)> {
        self.dirty.then(|| (self.revision, self.clone()))
    }

    pub fn mark_saved(&mut self, revision: u64) {
        if self.revision == revision {
            self.dirty = false;
        }
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Capture only graph entries reachable from this invocation. The caller
    /// can then verify files without holding the live graph lock.
    pub fn snapshot_for(&self, externs: &[ClientPath], need_rlib: bool) -> Self {
        let mut snapshot = Self::default();
        let mut stack: Vec<_> = externs.iter().cloned().map(|path| (path, true)).collect();
        while let Some((raw, direct)) = stack.pop() {
            let path = if need_rlib && !direct {
                sibling_rlib(&raw).unwrap_or(raw)
            } else {
                raw
            };
            if !snapshot.entries.contains_key(&path)
                && let Some(entry) = self.entries.get(&path)
            {
                stack.extend(entry.externs.iter().cloned().map(|path| (path, false)));
                snapshot.entries.insert(path, entry.clone());
            }
        }
        snapshot
    }

    /// As `snapshot_for`, but retain recently used completed records ahead of
    /// inactive history when the live graph next reaches capacity.
    pub fn snapshot_for_and_touch(&mut self, externs: &[ClientPath], need_rlib: bool) -> Self {
        let snapshot = self.snapshot_for(externs, need_rlib);
        self.generation = self.generation.wrapping_add(1);
        for path in snapshot.entries.keys() {
            if let Some(entry) = self.entries.get_mut(path)
                && entry.pending_since.is_none()
            {
                // Pending entries use their generation for producer ownership.
                entry.generation = self.generation;
            }
        }
        snapshot
    }

    pub fn complete_owned(&mut self, generation: u64, completion: Completion) {
        for (path, evidence) in completion.0 {
            let Some(entry) = self.entries.get_mut(&path) else {
                continue;
            };
            if entry.pending_since.is_none() || entry.generation != generation {
                continue;
            }
            let evidence = evidence.filter(|stamp| {
                entry.announced_only.is_none()
                    || (entry.size == stamp.size && entry.content_hash == Some(stamp.hash))
            });
            if let Some(ArtifactStamp { size, mtime, hash }) = evidence {
                entry.announced_only = None;
                entry.size = size;
                entry.mtime_ns = mtime;
                entry.content_hash = Some(hash);
                entry.pending_since = None;
            } else {
                self.entries.remove(&path);
            }
            self.changed();
        }
    }

    /// The files with an entry (`crabfarm doctor`).
    pub fn paths(&self) -> impl Iterator<Item = &ClientPath> {
        self.entries.keys()
    }

    /// `None`: not recorded; `Some(true)`: recorded and unchanged on disk;
    /// `Some(false)`: changed since it was recorded.
    pub fn state_of(&self, p: &ClientPath) -> Option<bool> {
        let e = self.entries.get(p)?;
        if e.pending_since.is_some() && e.announced_only.is_none() {
            return Some(true);
        }
        if e.announced_only.is_some() && e.content_hash.is_none() {
            return None;
        }
        Some(e.unchanged(&p.to_local()))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// An invocation was submitted: its products will have these externs.
    pub fn begin(&mut self, produces: &[ClientPath], externs: &[ClientPath]) {
        self.generation = self.generation.wrapping_add(1);
        self.begin_at(produces, externs, now_secs());
    }

    /// Start a scope whose cancellation cannot discard a newer producer.
    pub fn begin_owned(&mut self, produces: &[ClientPath], externs: &[ClientPath]) -> u64 {
        self.begin(produces, externs);
        self.generation
    }

    /// Register expected outputs before a local-only compiler starts. Files
    /// already present are not proof that this invocation produced them.
    pub fn begin_announced(&mut self, produces: &[ClientPath], externs: &[ClientPath]) -> u64 {
        let generation = self.begin_owned(produces, externs);
        for path in produces {
            if let Some(entry) = self.entries.get_mut(path) {
                entry.announced_only = Some(stamp(&path.to_local()));
            }
        }
        generation
    }

    /// Bind the first observed notification to a new, nonempty library file.
    /// Later notices cannot reset the baseline; it is checked again at finish.
    pub fn announce_owned(&mut self, generation: u64, evidence: Completion) {
        for (path, stamp) in evidence.0 {
            let Some(ArtifactStamp { size, mtime, hash }) = stamp else {
                continue;
            };
            let Some(entry) = self.entries.get_mut(&path) else {
                continue;
            };
            let Some(previous) = entry.announced_only else {
                continue;
            };
            if entry.generation == generation
                && entry.content_hash.is_none()
                && size != 0
                && Some((size, mtime)) != previous
            {
                entry.size = size;
                entry.mtime_ns = mtime;
                entry.content_hash = Some(hash);
            }
        }
    }

    /// Discard only still-pending entries belonging to this submission.
    pub fn abandon_owned(&mut self, produces: &[ClientPath], generation: u64) {
        self.finish_owned(produces, generation, false);
    }

    pub fn finish_owned(&mut self, produces: &[ClientPath], generation: u64, ok: bool) {
        for path in produces {
            if self.entries.get(path).is_some_and(|entry| {
                entry.pending_since.is_some() && entry.generation == generation
            }) {
                self.finish(std::slice::from_ref(path), ok);
            }
        }
    }

    fn begin_at(&mut self, produces: &[ClientPath], externs: &[ClientPath], now: u64) {
        self.begin_at_with_capacity(produces, externs, now, MAX_ENTRIES);
    }

    fn begin_at_with_capacity(
        &mut self,
        produces: &[ClientPath],
        externs: &[ClientPath],
        now: u64,
        max_entries: usize,
    ) {
        let new_entries = produces
            .iter()
            .filter(|path| !self.entries.contains_key(*path))
            .count();
        let keep = max_entries.saturating_sub(new_entries);
        if self.entries.len() > keep {
            self.prune_for_begin(
                produces,
                externs,
                now,
                keep.saturating_sub((max_entries / 10).max(1)),
            );
        }
        for p in produces {
            let previous = self.entries.insert(
                p.clone(),
                Entry {
                    generation: self.generation,
                    size: 0,
                    mtime_ns: 0,
                    externs: externs.to_vec(),
                    pending_since: Some(now),
                    content_hash: None,
                    announced_only: None,
                },
            );
            if previous.is_some_and(|entry| entry.pending_since.is_none()) {
                self.changed();
            }
        }
    }

    /// Evict the oldest records that cannot affect a live submission. Pending
    /// producers and the closures they may need are retained even when that
    /// temporarily leaves the graph above its nominal bound.
    fn prune_for_begin(
        &mut self,
        produces: &[ClientPath],
        externs: &[ClientPath],
        now: u64,
        keep: usize,
    ) {
        let mut protected = HashSet::new();
        let mut stack: Vec<ClientPath> = produces.iter().chain(externs).cloned().collect();
        for (path, entry) in &self.entries {
            if entry
                .pending_since
                .is_some_and(|started| now.saturating_sub(started) <= PENDING_TTL_SECS)
            {
                stack.push(path.clone());
            }
        }
        while let Some(path) = stack.pop() {
            if !protected.insert(path.clone()) {
                continue;
            }
            if let Some(entry) = self.entries.get(&path) {
                stack.extend(entry.externs.iter().cloned());
            }
            if let Some(rlib) = sibling_rlib(&path)
                && self.entries.contains_key(&rlib)
            {
                stack.push(rlib);
            }
        }

        let remove = self.entries.len().saturating_sub(keep);
        let mut candidates: Vec<_> = self
            .entries
            .iter()
            .filter(|(path, _)| !protected.contains(*path))
            .map(|(path, entry)| {
                (
                    path.clone(),
                    (
                        entry.pending_since.is_none(),
                        entry.generation,
                        entry.mtime_ns,
                    ),
                )
            })
            .collect();
        // Expired producers go first. Generation orders completed records by
        // their most recent production or use in this run; restored records
        // start at zero and are ordered by mtime until they are used.
        candidates.sort_unstable_by(|(a_path, a_age), (b_path, b_age)| {
            a_age.cmp(b_age).then_with(|| a_path.cmp(b_path))
        });
        let mut removed = false;
        for (path, _) in candidates.into_iter().take(remove) {
            removed |= self.entries.remove(&path).is_some();
        }
        if removed {
            self.changed();
        }
    }

    /// The invocation ended. On success the files are stamped; otherwise (or
    /// when a file is missing) the pending entry is dropped.
    pub fn finish(&mut self, produces: &[ClientPath], ok: bool) {
        for p in produces {
            let local = p.to_local();
            let stamped = if ok { stamp(&local) } else { None };
            match (self.entries.get_mut(p), stamped) {
                (Some(e), Some(_))
                    if e.announced_only
                        .is_some_and(|_| e.content_hash.is_some() && e.unchanged(&local)) =>
                {
                    e.pending_since = None;
                    e.announced_only = None;
                    self.dirty = true;
                }
                (Some(e), _) if e.announced_only.is_some() => {
                    // Do not stamp missing, unannounced or unexpectedly changed files.
                    self.entries.remove(p);
                    self.dirty = true;
                }
                (Some(e), Some((size, mtime_ns))) => {
                    e.size = size;
                    e.mtime_ns = mtime_ns;
                    e.pending_since = None;
                    e.content_hash = stable_hash(&p.to_local(), (size, mtime_ns));
                    self.changed();
                }
                (Some(_), None) => {
                    self.entries.remove(p);
                    self.changed();
                }
                (None, _) => {}
            }
        }
    }

    /// Record a finished invocation in one step (remote results, tests).
    pub fn record(&mut self, produces: &[ClientPath], externs: &[ClientPath]) {
        self.begin(produces, externs);
        self.finish(produces, true);
    }

    /// The `--extern` files plus everything they were built from, transitively.
    /// Every file on the way must be known and unchanged.
    pub fn closure(&self, externs: &[ClientPath]) -> Result<Vec<ClientPath>, Unknown> {
        self.closure_for(externs, false)
    }

    /// Like [`closure`], with `need_rlib = true` for linking crates (proc
    /// macros, CF-41): pipelined intermediate `lib` crates record `.rmeta` for
    /// their dependencies, whereas a proc macro links and needs the sibling
    /// `.rlib` of every transitive library dependency in `-L dependency=`.
    pub fn closure_for(
        &self,
        externs: &[ClientPath],
        need_rlib: bool,
    ) -> Result<Vec<ClientPath>, Unknown> {
        self.closure_at(externs, now_secs(), need_rlib)
    }

    fn closure_at(
        &self,
        externs: &[ClientPath],
        now: u64,
        need_rlib: bool,
    ) -> Result<Vec<ClientPath>, Unknown> {
        let mut seen: HashSet<ClientPath> = HashSet::new();
        let mut order: Vec<ClientPath> = Vec::new();
        let mut stack: Vec<(ClientPath, bool)> =
            externs.iter().rev().cloned().map(|p| (p, true)).collect();
        while let Some((raw, is_direct)) = stack.pop() {
            let p = if need_rlib && !is_direct {
                sibling_rlib(&raw).unwrap_or(raw)
            } else {
                raw
            };
            if !seen.insert(p.clone()) {
                continue;
            }
            let e = self
                .entries
                .get(&p)
                .ok_or_else(|| Unknown::NotRecorded(p.clone()))?;
            match e.pending_since {
                Some(t) if now.saturating_sub(t) <= PENDING_TTL_SECS => {
                    if e.announced_only.is_some() {
                        if e.content_hash.is_none() {
                            return Err(Unknown::NotRecorded(p));
                        }
                        if !e.unchanged(&p.to_local()) {
                            return Err(Unknown::Changed(p));
                        }
                    }
                }
                Some(_) => return Err(Unknown::NotRecorded(p)),
                None => {
                    if !e.unchanged(&p.to_local()) {
                        return Err(Unknown::Changed(p));
                    }
                }
            }
            for x in e.externs.iter().rev() {
                stack.push((x.clone(), false));
            }
            order.push(p);
        }
        Ok(order)
    }
}

#[cfg(test)]
mod tests;
