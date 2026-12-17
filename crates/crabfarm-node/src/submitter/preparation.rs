//! Input collection and hashing for scheduling and compile-cache keys.

use super::{SubmitInfo, under_prefix};
use crate::depgraph::is_proc_macro_lib;
use crate::inputs::{self, CollectError};
use crate::node::{Node, lock};
use crate::proto::{BlobHash, ClientPath, EnvValue, InputFile, JobSpec, LocalReason};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// Input preparation has no access to transport, admission, activity or node lifecycle.
struct PreparationContext {
    policy: PreparationPolicy,
    data_dir: PathBuf,
    dependencies: Arc<std::sync::Mutex<crate::depgraph::DepGraph>>,
    hashes: Arc<std::sync::Mutex<inputs::HashCache>>,
    link_compiler: Option<crate::toolchain::Installed>,
}

struct PreparationPolicy {
    extra_inputs: Vec<crate::config::ExtraInputs>,
    local_only: Vec<String>,
    sensitive: Vec<String>,
    remote_linking: bool,
}

impl PreparationContext {
    fn from_node(node: &Node, spec: &JobSpec) -> Self {
        Self {
            policy: PreparationPolicy {
                extra_inputs: node.cfg.extra_inputs.clone(),
                local_only: node.cfg.local_only.clone(),
                sensitive: node.cfg.sensitive.clone(),
                remote_linking: node.cfg.remote_linking,
            },
            data_dir: node.data_dir.clone(),
            dependencies: node.depgraph.clone(),
            hashes: node.hashes.clone(),
            link_compiler: spec
                .link_profile
                .and_then(|_| node.toolchains.installed_for(&spec.toolchain, &spec.target)),
        }
    }
}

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
    has_declared: bool,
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

fn same_path(a: &ClientPath, b: &ClientPath) -> bool {
    a.starts_with(b) && b.starts_with(a)
}

/// Bound staged inputs by client path, not by the number of collection sources.
#[derive(Default)]
struct InputBudget {
    seen: HashSet<ClientPath>,
    total: u64,
}

impl InputBudget {
    fn add(&mut self, path: &ClientPath, size: u64) -> Result<bool, CollectError> {
        if size > inputs::MAX_FILE {
            return Err(CollectError::FileTooLarge {
                size,
                limit: inputs::MAX_FILE,
            });
        }
        if self.seen.contains(path) {
            return Ok(false);
        }
        let total = self.total.saturating_add(size);
        if total > inputs::MAX_TOTAL {
            return Err(CollectError::TotalTooLarge {
                size: total,
                limit: inputs::MAX_TOTAL,
            });
        }
        self.total = total;
        self.seen.insert(path.clone());
        Ok(true)
    }
}

/// Resolve the operator's exact package match. Do not allow a declaration to
/// follow aliases or to override a policy on either spelling of a file.
fn declared_files(
    context: &PreparationContext,
    package: &std::path::Path,
    spec: &JobSpec,
    info: &SubmitInfo,
) -> Result<HashSet<ClientPath>, PrepError> {
    let fail = PrepError::Local(LocalReason::NotEligible);
    let Some(package) = ClientPath::from_local(package, std::path::Path::new(".")) else {
        return Err(fail);
    };
    let Some(entry) = context.policy.extra_inputs.iter().find(|entry| {
        ClientPath::parse(package.style, &entry.package).is_some_and(|p| same_path(&package, &p))
    }) else {
        return Ok(HashSet::new());
    };
    let canonical = |path: &ClientPath| {
        ClientPath::from_local(
            &path.to_local().canonicalize().ok()?,
            std::path::Path::new("."),
        )
    };
    let home = ClientPath::from_local(&context.data_dir, std::path::Path::new("."))
        .ok_or(PrepError::Local(LocalReason::NotEligible))?;
    let real_home = canonical(&home).ok_or(PrepError::Local(LocalReason::NotEligible))?;
    let protected = |path: &ClientPath| {
        under_prefix(&context.policy.local_only, path)
            || under_prefix(&context.policy.sensitive, path)
            || path.starts_with(&home)
            || path.starts_with(&real_home)
    };
    if !canonical(&package).is_some_and(|p| same_path(&package, &p)) {
        return Err(fail);
    }
    entry
        .files
        .iter()
        .map(|file| {
            let path = ClientPath::parse(package.style, file)
                .ok_or(PrepError::Local(LocalReason::NotEligible))?;
            let resolved = canonical(&path).ok_or(PrepError::Local(LocalReason::NotEligible))?;
            if protected(&path) || protected(&resolved) {
                return Err(PrepError::Local(LocalReason::LocalOnlyPath));
            }
            if !same_path(&path, &resolved)
                || path.starts_with(&spec.out_dir)
                || info.outputs.iter().any(|output| same_path(&path, output))
            {
                return Err(PrepError::Local(LocalReason::NotEligible));
            }
            Ok(path)
        })
        .collect()
}

/// Collect and hash everything the job needs (DESIGN section 8).
fn build_inputs(
    context: &PreparationContext,
    spec: &JobSpec,
    info: &SubmitInfo,
    policy: crate::config::ProcMacroPolicy,
) -> Result<Built, PrepError> {
    if let Some(expected) = spec.link_profile {
        if !context.policy.remote_linking
            || !info.link_libs.is_empty()
            || info
                .search_dirs
                .iter()
                .any(|(kind, _)| kind != "dependency")
            || !spec.no_retain
        {
            return Err(PrepError::Local(LocalReason::Linking));
        }
        let installed = context
            .link_compiler
            .as_ref()
            .ok_or(PrepError::Local(LocalReason::Linking))?;
        let profile = crabfarm_compiler::msvc_linking::discover(&installed.rustc)
            .map_err(|_| PrepError::Local(LocalReason::Linking))?;
        if profile.fingerprint != expected {
            return Err(PrepError::Local(LocalReason::Linking));
        }
    }
    // Use the same verified closure for strict policy and for shipping inputs.
    // Unknown or changed dependencies cannot enter the cache or go remote.
    let need_rlib = spec.link_profile.is_some() || is_proc_macro_crate(spec);
    let dependencies = lock(&context.dependencies).snapshot_for_and_touch(&info.externs, need_rlib);
    let closure = dependencies
        .closure_for(&info.externs, need_rlib)
        .map_err(PrepError::UnknownDep)?;
    let has_proc_macro = closure.iter().any(is_proc_macro_lib);
    if spec.link_profile.is_some()
        && closure
            .iter()
            .any(|path| !crabfarm_compiler::msvc_linking::is_rust_dependency(path))
    {
        return Err(PrepError::Local(LocalReason::Linking));
    }
    if has_proc_macro && policy == crate::config::ProcMacroPolicy::Strict {
        return Err(PrepError::StrictProcMacro);
    }

    let manifest = env_path(spec, "CARGO_MANIFEST_DIR");
    let pkg = manifest
        .as_ref()
        .map(ClientPath::to_local)
        .or_else(|| info.input.to_local().parent().map(PathBuf::from))
        .ok_or(PrepError::Local(LocalReason::NotEligible))?;
    let out_dir_env = env_path(spec, "OUT_DIR").map(|p| p.to_local());
    let search: Vec<(String, PathBuf)> = info
        .search_dirs
        .iter()
        .filter(|(k, _)| k == "native" || k == "all")
        .map(|(k, p)| (k.clone(), p.to_local()))
        .collect();
    let declared = if manifest
        .as_ref()
        .is_some_and(|root| info.input.starts_with(root))
    {
        declared_files(context, &pkg, spec, info)?
    } else {
        HashSet::new()
    };
    let collected = inputs::collect(
        &pkg,
        out_dir_env.as_deref(),
        &search,
        &info.link_libs,
        spec.target.contains("msvc"),
    );
    let collect_error = |e| match e {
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
    };
    let mut collected = collected.map_err(collect_error)?;
    for path in &declared {
        if let Err(error) = collected.add_declared(&path.to_local(), &pkg, out_dir_env.as_deref()) {
            return Err(match error {
                CollectError::Io(_) => PrepError::Local(LocalReason::NotEligible),
                other => collect_error(other),
            });
        }
    }

    let macro_paths: Vec<ClientPath> = closure
        .iter()
        .filter(|c| is_proc_macro_lib(c))
        .cloned()
        .collect();

    let mut budget = InputBudget::default();
    let mut inputs_out: Vec<InputFile> = Vec::new();
    let mut files: HashMap<BlobHash, PathBuf> = HashMap::new();
    let mut add = |path: PathBuf,
                   executable: bool,
                   collected_size: u64,
                   dependency: bool|
     -> Result<(), PrepError> {
        let client = ClientPath::from_local(&path, std::path::Path::new("."))
            .ok_or(PrepError::Local(LocalReason::NotEligible))?;
        let unique = budget.add(&client, collected_size).map_err(|error| {
            tracing::info!(
                crate_name = spec.crate_name.as_str(),
                dependency,
                "running locally: {error}"
            );
            PrepError::Local(LocalReason::TooLarge)
        })?;
        if !unique {
            return Ok(());
        }
        let (hash, size) = if declared.iter().any(|p| same_path(p, &client)) {
            inputs::hash_declared(&path)
        } else {
            lock(&context.hashes).hash(&client, &path)
        }
        .map_err(|_| PrepError::Local(LocalReason::NotEligible))?;
        if size != collected_size {
            return Err(PrepError::Local(LocalReason::NotEligible));
        }
        inputs_out.push(InputFile {
            path: client,
            hash,
            size,
            executable,
        });
        files.entry(hash).or_insert(path);
        Ok(())
    };
    for (path, size, exec) in collected.files {
        add(path, exec, size, false)?;
    }
    for c in closure {
        let local = c.to_local();
        let size = std::fs::metadata(&local)
            .map(|m| m.len())
            .map_err(|_| PrepError::UnknownDep(crate::depgraph::Unknown::Changed(c.clone())))?;
        add(local, false, size, true)?;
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
        has_declared: !declared.is_empty(),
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
        let context = PreparationContext::from_node(self, &spec);
        let spec_for_build = spec.clone();
        let info_for_build = SubmitInfo {
            repo_name: None,
            produces: Vec::new(),
            outputs: Vec::new(),
            externs: info.externs.clone(),
            input: info.input.clone(),
            search_dirs: info.search_dirs.clone(),
            link_libs: info.link_libs.clone(),
        };
        let built = self
            .tasks
            .blocking(move || build_inputs(&context, &spec_for_build, &info_for_build, policy))
            .await;
        self.time_since("prepare", started);
        let built = built.map_err(|_| PrepError::Local(LocalReason::NotEligible))??;

        spec.needs_host |= built.has_proc_macro;
        spec.shared_cache = !spec.cache_paths.is_empty()
            && !built.has_declared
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
