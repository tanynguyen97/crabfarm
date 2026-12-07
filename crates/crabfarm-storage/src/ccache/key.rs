//! Canonical invocation hashing and dep-info coverage checks.

use super::{CACHE_FORMAT, CacheKey};
use crate::proto::{Arg, ClientPath, EnvValue, InputFile, JobSpec, PathStyle};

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
pub fn cache_key(original: &JobSpec) -> CacheKey {
    let normalized;
    let spec = if original.shared_cache {
        normalized = normalized_spec(original);
        &normalized
    } else {
        original
    };
    let mut e = Enc(blake3::Hasher::new_derive_key("crabfarm compile cache key"));
    e.num(1, CACHE_FORMAT as u64);
    if let Some(profile) = spec.link_profile {
        e.bytes(43, &profile.0);
    }
    e.num(40, u64::from(spec.shared_cache));
    e.num(41, spec.cache_paths.len() as u64);
    for (_, logical) in &spec.cache_paths {
        e.path(42, logical);
    }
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

/// Only declared path roles are normalized; arbitrary strings are never edited.
fn normalized_spec(original: &JobSpec) -> JobSpec {
    let mut spec = original.clone();
    let map =
        |p: &ClientPath| crabfarm_protocol::paths::cache_path(p, &original.cache_paths, false);
    spec.cwd = map(&spec.cwd);
    spec.out_dir = map(&spec.out_dir);
    for arg in &mut spec.args {
        match arg {
            Arg::Path(p) | Arg::PrefixedPath { path: p, .. } => *p = map(p),
            Arg::RemapFrom { from, .. } => *from = map(from),
            Arg::Plain(_) => {}
        }
    }
    for (_, value) in &mut spec.env {
        if let EnvValue::Path(p) = value {
            *p = map(p);
        }
    }
    for input in &mut spec.inputs {
        input.path = map(&input.path);
    }
    spec
}
