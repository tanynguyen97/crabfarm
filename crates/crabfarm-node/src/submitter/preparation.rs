//! Input collection and hashing for scheduling and compile-cache keys.

use super::SubmitInfo;
use crate::depgraph::is_proc_macro_lib;
use crate::inputs::{self, CollectError};
use crate::node::{Node, lock};
use crate::proto::{BlobHash, ClientPath, EnvValue, InputFile, JobSpec, LocalReason};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) fn env_path(spec: &JobSpec, name: &str) -> Option<ClientPath> {
    spec.env
        .iter()
        .find(|(k, _)| k == name)
        .and_then(|(_, v)| match v {
            EnvValue::Path(p) => Some(p.clone()),
            EnvValue::Plain(_) => None,
        })
}

/// A job with its inputs collected.
pub(super) struct Prepared {
    pub(super) spec: JobSpec,
    pub(super) files: HashMap<BlobHash, PathBuf>,
    /// Content hashes of the proc-macro libraries in the `--extern` closure.
    pub(super) macros: Vec<BlobHash>,
}

/// The primary input file must be one of the hashed inputs: a source outside
/// the package directory is not in the key (DESIGN section 16).
pub(super) fn covers_input(spec: &JobSpec, input: &ClientPath) -> bool {
    spec.inputs.iter().any(|i| i.path == *input)
}

struct Built {
    inputs: Vec<InputFile>,
    files: HashMap<BlobHash, PathBuf>,
    has_proc_macro: bool,
    macros: Vec<BlobHash>,
}

/// Why preparing a job's inputs failed. Kept richer than `LocalReason` so
/// `unknown_dep.*` counters are incremented only when a job actually falls
/// back for `UnknownDependency`, not when `plan` picks `NoPeer`/`LocalSlotFree`
/// (CF-44).
pub(super) enum PrepError {
    Local(LocalReason),
    UnknownDep(crate::depgraph::Unknown),
    StrictProcMacro,
}

/// True when `spec.args` compiles a `proc-macro` crate (which links and needs
/// transitive `.rlib` files rather than `.rmeta`, CF-41).
fn is_proc_macro_crate(spec: &JobSpec) -> bool {
    let mut i = 0;
    while i < spec.args.len() {
        if let crate::proto::Arg::Plain(a) = &spec.args[i] {
            let val = if a == "--crate-type" {
                i += 1;
                match spec.args.get(i) {
                    Some(crate::proto::Arg::Plain(v)) => Some(v.as_str()),
                    _ => None,
                }
            } else {
                a.strip_prefix("--crate-type=")
            };
            if let Some(v) = val
                && v.split(',').any(|t| t.trim() == "proc-macro")
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Collect and hash everything the job needs (DESIGN section 8).
fn build_inputs(
    node: &Node,
    spec: &JobSpec,
    info: &SubmitInfo,
    policy: crate::config::ProcMacroPolicy,
) -> Result<Built, PrepError> {
    // Use the same verified closure for strict policy and for shipping inputs.
    // Unknown or changed dependencies cannot enter the cache or go remote.
    let need_rlib = is_proc_macro_crate(spec);
    let dependencies = lock(&node.depgraph).snapshot_for(&info.externs, need_rlib);
    let closure = dependencies
        .closure_for(&info.externs, need_rlib)
        .map_err(PrepError::UnknownDep)?;
    let has_proc_macro = closure.iter().any(is_proc_macro_lib);
    if has_proc_macro && policy == crate::config::ProcMacroPolicy::Strict {
        return Err(PrepError::StrictProcMacro);
    }

    let pkg = env_path(spec, "CARGO_MANIFEST_DIR")
        .map(|p| p.to_local())
        .or_else(|| info.input.to_local().parent().map(PathBuf::from))
        .ok_or(PrepError::Local(LocalReason::NotEligible))?;
    let out_dir_env = env_path(spec, "OUT_DIR").map(|p| p.to_local());
    let search: Vec<(String, PathBuf)> = info
        .search_dirs
        .iter()
        .filter(|(k, _)| k == "native" || k == "all")
        .map(|(k, p)| (k.clone(), p.to_local()))
        .collect();
    let collected = inputs::collect(
        &pkg,
        out_dir_env.as_deref(),
        &search,
        &info.link_libs,
        spec.target.contains("msvc"),
    )
    .map_err(|e| match e {
        CollectError::FileTooLarge { .. } | CollectError::TotalTooLarge { .. } => {
            tracing::info!(
                crate_name = spec.crate_name.as_str(),
                "running locally: {e}"
            );
            PrepError::Local(LocalReason::TooLarge)
        }
        CollectError::EmbeddedLocalPath => {
            tracing::info!(
                crate_name = spec.crate_name.as_str(),
                "running locally: {e}"
            );
            PrepError::Local(LocalReason::NotEligible)
        }
        other => {
            tracing::debug!(
                crate_name = spec.crate_name.as_str(),
                "input collection: {other}"
            );
            PrepError::Local(LocalReason::NotEligible)
        }
    })?;

    let macro_paths: Vec<ClientPath> = closure
        .iter()
        .filter(|c| is_proc_macro_lib(c))
        .cloned()
        .collect();

    let mut seen: HashSet<ClientPath> = HashSet::new();
    let mut inputs_out: Vec<InputFile> = Vec::new();
    let mut files: HashMap<BlobHash, PathBuf> = HashMap::new();
    let mut total = collected.total;
    let mut add = |path: PathBuf, executable: bool| -> Result<(), PrepError> {
        let client = ClientPath::from_local(&path, std::path::Path::new("."))
            .ok_or(PrepError::Local(LocalReason::NotEligible))?;
        if !seen.insert(client.clone()) {
            return Ok(());
        }
        let (hash, size) = lock(&node.hashes)
            .hash(&client, &path)
            .map_err(|_| PrepError::Local(LocalReason::NotEligible))?;
        inputs_out.push(InputFile {
            path: client,
            hash,
            size,
            executable,
        });
        files.entry(hash).or_insert(path);
        Ok(())
    };
    for (path, _size, exec) in collected.files {
        add(path, exec)?;
    }
    for c in closure {
        let local = c.to_local();
        let size = std::fs::metadata(&local)
            .map(|m| m.len())
            .map_err(|_| PrepError::UnknownDep(crate::depgraph::Unknown::Changed(c.clone())))?;
        if size > inputs::MAX_FILE {
            tracing::info!(
                crate_name = spec.crate_name.as_str(),
                size_bytes = size,
                limit_bytes = inputs::MAX_FILE,
                "running locally: single dependency input exceeds per-file size cap"
            );
            return Err(PrepError::Local(LocalReason::TooLarge));
        }
        total = total.saturating_add(size);
        if total > inputs::MAX_TOTAL {
            tracing::info!(
                crate_name = spec.crate_name.as_str(),
                size_bytes = total,
                limit_bytes = inputs::MAX_TOTAL,
                "running locally: total job inputs including dependencies exceed total size cap"
            );
            return Err(PrepError::Local(LocalReason::TooLarge));
        }
        add(local, false)?;
    }
    let mut macros: Vec<BlobHash> = inputs_out
        .iter()
        .filter(|i| macro_paths.contains(&i.path))
        .map(|i| i.hash)
        .collect();
    macros.sort_by_key(|h| h.0);
    macros.dedup();
    Ok(Built {
        inputs: inputs_out,
        files,
        has_proc_macro,
        macros,
    })
}

impl Node {
    pub(super) fn note_strict_proc_macro(&self, crate_name: &str) -> LocalReason {
        self.count("proc_macro_strict_local", 1);
        tracing::info!(
            crate_name,
            "running locally: strict proc-macro input policy"
        );
        LocalReason::NotEligible
    }

    /// Collect and hash the inputs of a job and complete its spec with them
    /// (DESIGN section 8). Shared by the scheduler and the compile cache, whose
    /// key needs the same hashes.
    pub(super) async fn prepare(
        self: &Arc<Self>,
        mut spec: JobSpec,
        info: &SubmitInfo,
        sensitive: bool,
        policy: crate::config::ProcMacroPolicy,
    ) -> Result<Prepared, PrepError> {
        // Inputs cost disk and CPU.
        let started = std::time::Instant::now();
        let _prep = self
            .prep_sem
            .acquire()
            .await
            .map_err(|_| PrepError::Local(LocalReason::NotEligible))?;
        let node = self.clone();
        let spec_for_build = spec.clone();
        let info_for_build = SubmitInfo {
            produces: Vec::new(),
            outputs: Vec::new(),
            externs: info.externs.clone(),
            input: info.input.clone(),
            search_dirs: info.search_dirs.clone(),
            link_libs: info.link_libs.clone(),
        };
        let built = self
            .tasks
            .blocking(move || build_inputs(&node, &spec_for_build, &info_for_build, policy))
            .await;
        self.time_since("prepare", started);
        let built = built.map_err(|_| PrepError::Local(LocalReason::NotEligible))??;

        spec.needs_host |= built.has_proc_macro;
        spec.shared_cache = !spec.cache_paths.is_empty()
            && !spec.needs_host
            && spec.extra_env.is_empty()
            && spec.build_env.is_empty()
            && spec.target == spec.toolchain.host;
        if !spec.cache_paths.is_empty() {
            self.count(
                if spec.shared_cache {
                    "cache_shared_eligible"
                } else if spec.needs_host {
                    "cache_shared_skipped.proc_macro"
                } else {
                    "cache_shared_skipped.environment_or_target"
                },
                1,
            );
        }
        spec.no_retain |= !self.settings().retain_blobs || sensitive;
        let mut dirs: Vec<ClientPath> = vec![spec.out_dir.clone()];
        dirs.extend(info.search_dirs.iter().map(|(_, p)| p.clone()));
        dirs.extend(env_path(&spec, "OUT_DIR"));
        dirs.sort();
        dirs.dedup();
        spec.dirs = dirs;
        spec.inputs = built.inputs;
        Ok(Prepared {
            spec,
            files: built.files,
            macros: built.macros,
        })
    }
}

#[cfg(test)]
mod tests;
