//! Collect the input files of a job (DESIGN section 8, items 1, 2
//! and 4; the dependency closure, item 3, is `depgraph`, package D) and hash
//! them with a persistent cache.

use crate::proto::{BlobHash, ClientPath};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

pub const MAX_FILE: u64 = 256 * 1024 * 1024;
pub const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct Collected {
    /// (absolute local path, size, executable)
    pub files: Vec<(PathBuf, u64, bool)>,
    pub total: u64,
}

#[derive(Debug)]
pub enum CollectError {
    FileTooLarge {
        size: u64,
        limit: u64,
    },
    TotalTooLarge {
        size: u64,
        limit: u64,
    },
    MissingNativeLib(String),
    /// A generated `.rs` file in `OUT_DIR` embeds the submitter's literal
    /// package or `OUT_DIR` path (CF-43, e.g. `khronos_api`), so rustc on a
    /// peer would try to open that unmapped path outside its sandbox.
    EmbeddedLocalPath,
    Io(std::io::Error),
}

impl From<std::io::Error> for CollectError {
    fn from(e: std::io::Error) -> Self {
        CollectError::Io(e)
    }
}

impl From<walkdir::Error> for CollectError {
    fn from(e: walkdir::Error) -> Self {
        CollectError::Io(e.into())
    }
}

impl std::fmt::Display for CollectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CollectError::FileTooLarge { size, limit } => {
                write!(
                    f,
                    "single input file is {size} bytes (per-file limit {limit} bytes)"
                )
            }
            CollectError::TotalTooLarge { size, limit } => {
                write!(
                    f,
                    "total job inputs are {size} bytes (total limit {limit} bytes)"
                )
            }
            CollectError::MissingNativeLib(n) => {
                write!(f, "native library `{n}` not found in the search dirs")
            }
            CollectError::EmbeddedLocalPath => {
                write!(f, "generated file in OUT_DIR embeds a local path")
            }
            CollectError::Io(e) => write!(f, "reading job inputs: {e}"),
        }
    }
}

impl std::error::Error for CollectError {}

/// Package dir (skip `target/`, `.git/`, dot-dirs anywhere, dot-files directly
/// in the package dir such as `.env` and `.npmrc`, files > MAX_FILE),
/// `OUT_DIR` contents, and native libs for static `-l` libraries (`name.lib`
/// for msvc targets, `lib<name>.a` otherwise) from `native`/`all` search dirs.
/// Exceeding MAX_TOTAL is `TotalTooLarge`.
///
/// Deliberate choices:
/// - `target` is skipped only directly under the package dir, so a source
///   module directory `src/target/` is kept. A target dir that lives elsewhere
///   inside the package dir is not known here; callers pass the package dir.
/// - A file over MAX_FILE in the package dir is skipped (it is almost surely
///   not a source); in `OUT_DIR` it is `FileTooLarge`, because the build needs it.
/// - Symlinks are never followed as directories. A symlink to a regular file
///   inside the same tree is recorded under the link's path; every other
///   symlink is skipped.
pub fn collect(
    package_dir: &Path,
    out_dir_env: Option<&Path>,
    search_dirs: &[(String, PathBuf)],
    link_libs: &[(String, String)],
    target_is_msvc: bool,
) -> Result<Collected, CollectError> {
    collect_with_limits(
        package_dir,
        out_dir_env,
        search_dirs,
        link_libs,
        target_is_msvc,
        MAX_FILE,
        MAX_TOTAL,
    )
}

struct Acc {
    files: Vec<(PathBuf, u64, bool)>,
    total: u64,
    seen: HashSet<PathBuf>,
    max_total: u64,
}

impl Acc {
    fn add(&mut self, path: PathBuf, size: u64, exec: bool) -> Result<(), CollectError> {
        if !self.seen.insert(path.clone()) {
            return Ok(());
        }
        self.total = self.total.saturating_add(size);
        if self.total > self.max_total {
            return Err(CollectError::TotalTooLarge {
                size: self.total,
                limit: self.max_total,
            });
        }
        self.files.push((path, size, exec));
        Ok(())
    }
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Walk `root`; `is_package` selects the skip rules for the package dir.
fn walk(root: &Path, is_package: bool, max_file: u64, acc: &mut Acc) -> Result<(), CollectError> {
    let canon_root = root.canonicalize()?;
    let walker = WalkDir::new(root)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            if !is_package || e.depth() == 0 {
                return true;
            }
            let name = e.file_name().to_string_lossy();
            if !e.file_type().is_dir() {
                // A dot-FILE directly in the package dir (`.env`, `.npmrc`,
                // `.netrc`, ...) is where credentials and local settings live;
                // rustc never reads one, so it is not sent to a peer (CF-19).
                return !(e.depth() == 1 && name.starts_with('.'));
            }
            !(name.starts_with('.') || (e.depth() == 1 && name == "target"))
        });
    for entry in walker {
        let entry = entry?;
        let ft = entry.file_type();
        let (meta, path) = if ft.is_symlink() {
            // Only a link to a regular file inside the tree counts.
            let Ok(canon) = entry.path().canonicalize() else {
                continue;
            };
            if !canon.starts_with(&canon_root) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(entry.path()) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            (meta, entry.path().to_path_buf())
        } else if ft.is_file() {
            (entry.metadata()?, entry.path().to_path_buf())
        } else {
            continue;
        };
        if meta.len() > max_file {
            if is_package {
                continue;
            }
            return Err(CollectError::FileTooLarge {
                size: meta.len(),
                limit: max_file,
            });
        }
        acc.add(path, meta.len(), is_executable(&meta))?;
    }
    Ok(())
}

/// Spellings under which a local directory path can appear inside a generated
/// `.rs` file in `OUT_DIR` (raw `\`, forward `/`, backslash `\`, and escaped `\\`).
fn path_needles(dirs: &[&Path]) -> Vec<String> {
    let mut out = Vec::new();
    for dir in dirs {
        let s = dir.to_string_lossy();
        let trimmed = s.trim_end_matches(['\\', '/']);
        if trimmed.len() < 3 {
            continue;
        }
        let mut variants = vec![
            trimmed.to_string(),
            trimmed.replace('\\', "/"),
            trimmed.replace('\\', "\\\\"),
        ];
        if cfg!(windows) && trimmed.contains('/') {
            let bs = trimmed.replace('/', "\\");
            variants.push(bs.replace('\\', "\\\\"));
            variants.push(bs);
        }
        for v in variants {
            let v = if cfg!(windows) {
                v.to_ascii_lowercase()
            } else {
                v
            };
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// True when a generated `.rs` file in `OUT_DIR` contains a non-comment line
/// mentioning one of the submitter's local directory paths (CF-43, e.g.
/// `khronos_api` baking `CARGO_MANIFEST_DIR` into `include_bytes!`). Streams
/// line-by-line and fails closed (`true`) on non-UTF-8 `.rs` files.
fn rs_embeds_local_path(path: &Path, needles: &[String]) -> std::io::Result<bool> {
    use std::io::{BufRead, BufReader};
    if needles.is_empty()
        || !path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
    {
        return Ok(false);
    }
    let mut reader = BufReader::new(std::fs::File::open(path)?);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        let Ok(line) = std::str::from_utf8(&buf) else {
            // Non-UTF-8 `.rs` in OUT_DIR: fail closed and run locally.
            return Ok(true);
        };
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        if cfg!(windows) {
            let lower = trimmed.to_ascii_lowercase();
            if needles.iter().any(|n| lower.contains(n.as_str())) {
                return Ok(true);
            }
        } else if needles.iter().any(|n| trimmed.contains(n.as_str())) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn collect_with_limits(
    package_dir: &Path,
    out_dir_env: Option<&Path>,
    search_dirs: &[(String, PathBuf)],
    link_libs: &[(String, String)],
    target_is_msvc: bool,
    max_file: u64,
    max_total: u64,
) -> Result<Collected, CollectError> {
    let mut acc = Acc {
        files: Vec::new(),
        total: 0,
        seen: HashSet::new(),
        max_total,
    };
    walk(package_dir, true, max_file, &mut acc)?;
    if let Some(out) = out_dir_env {
        walk(out, false, max_file, &mut acc)?;
        let needles = path_needles(&[package_dir, out]);
        for (path, _, _) in &acc.files {
            if path.starts_with(out) && rs_embeds_local_path(path, &needles)? {
                return Err(CollectError::EmbeddedLocalPath);
            }
        }
    }
    for (kind, name) in link_libs {
        // Only static libraries are read at compile time of an rlib.
        if kind.split(':').next() != Some("static") {
            continue;
        }
        let file = if target_is_msvc {
            format!("{name}.lib")
        } else {
            format!("lib{name}.a")
        };
        let found = search_dirs
            .iter()
            .filter(|(k, _)| k == "native" || k == "all")
            .map(|(_, d)| d.join(&file))
            .find(|p| p.is_file());
        let Some(path) = found else {
            return Err(CollectError::MissingNativeLib(name.clone()));
        };
        let meta = std::fs::metadata(&path)?;
        if meta.len() > max_file {
            return Err(CollectError::FileTooLarge {
                size: meta.len(),
                limit: max_file,
            });
        }
        acc.add(path, meta.len(), is_executable(&meta))?;
    }
    Ok(Collected {
        files: acc.files,
        total: acc.total,
    })
}

impl Collected {
    /// Add an operator-approved file without scanning the surrounding directory.
    pub fn add_declared(
        &mut self,
        path: &Path,
        package: &Path,
        out_dir: Option<&Path>,
    ) -> Result<(), CollectError> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "declared input is not a regular file",
            )
            .into());
        }
        if meta.len() > MAX_FILE {
            return Err(CollectError::FileTooLarge {
                size: meta.len(),
                limit: MAX_FILE,
            });
        }
        let mut roots = vec![package, path.parent().unwrap_or(package)];
        roots.extend(out_dir);
        if rs_embeds_local_path(path, &path_needles(&roots))? {
            return Err(CollectError::EmbeddedLocalPath);
        }
        if self.files.iter().any(|(existing, _, _)| existing == path) {
            return Ok(());
        }
        let total = self.total.saturating_add(meta.len());
        if total > MAX_TOTAL {
            return Err(CollectError::TotalTooLarge {
                size: total,
                limit: MAX_TOTAL,
            });
        }
        self.files.push((path.to_path_buf(), meta.len(), false));
        self.total = total;
        Ok(())
    }
}

/// Hash a declared file afresh, independently of the stamp-based hash cache.
pub fn hash_declared(path: &Path) -> std::io::Result<(BlobHash, u64)> {
    let invalid = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "declared input changed during preparation",
        )
    };
    let before = std::fs::symlink_metadata(path)?;
    if !before.is_file() || before.len() > MAX_FILE {
        return Err(invalid());
    }
    let mut hasher = blake3::Hasher::new();
    use std::io::Read as _;
    hasher.update_reader(std::fs::File::open(path)?.take(MAX_FILE + 1))?;
    let after = std::fs::symlink_metadata(path)?;
    if !after.is_file()
        || before.len() != hasher.count()
        || before.len() != after.len()
        || mtime_nanos(&before)? != mtime_nanos(&after)?
    {
        return Err(invalid());
    }
    Ok((BlobHash(*hasher.finalize().as_bytes()), hasher.count()))
}

/// Hash cache keyed by client path, valid while (size, mtime nanos) match.
/// Persisted by the node (postcard file).
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct HashCache {
    pub entries: std::collections::HashMap<ClientPath, (u64, i128, BlobHash)>,
}

/// An mtime this close to "now" may still change without changing the stamp
/// (coarse file system clocks), so such a hash is not remembered.
const RACY_WINDOW_NANOS: i128 = 2_000_000_000;

fn mtime_nanos(meta: &std::fs::Metadata) -> std::io::Result<i128> {
    Ok(match meta.modified()?.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    })
}

fn now_nanos() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i128)
}

impl HashCache {
    /// BLAKE3 of the file (streaming) unless a matching entry exists.
    /// Returns (hash, size).
    pub fn hash(&mut self, client: &ClientPath, path: &Path) -> std::io::Result<(BlobHash, u64)> {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        let (size, mtime) = (meta.len(), mtime_nanos(&meta)?);
        if let Some((s, m, h)) = self.entries.get(client)
            && *s == size
            && *m == mtime
        {
            return Ok((*h, size));
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(std::fs::File::open(path)?)?;
        let read = hasher.count();
        let hash = BlobHash(*hasher.finalize().as_bytes());
        // Remember it only if the file did not change underneath us and its
        // stamp is old enough to be trustworthy.
        let after = std::fs::metadata(path)?;
        let stable = after.len() == size && mtime_nanos(&after)? == mtime && read == size;
        if stable && now_nanos() - mtime > RACY_WINDOW_NANOS {
            self.entries.insert(client.clone(), (size, mtime, hash));
        } else {
            self.entries.remove(client);
        }
        Ok((hash, read))
    }
}

#[cfg(test)]
mod tests;
