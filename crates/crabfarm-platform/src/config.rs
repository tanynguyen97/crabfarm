//! Node configuration and data directory (DESIGN sections 3 and 12).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Default maximum number of toolchains installed automatically.
pub const DEFAULT_MAX_AUTO_TOOLCHAINS: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub node_name: String,
    pub listen: String,
    pub slots: u32,
    pub accept_remote_jobs: bool,
    /// Host complete Remote Builds from authenticated peers, including supported
    /// retained, registry and worker workflows. Applied live; off by default.
    pub remote_build: bool,
    pub peers: Vec<String>,
    pub auto_install: bool,
    /// Most toolchains this node installs on its own for peers (DESIGN section 7).
    pub max_auto_toolchains: usize,
    pub remote_incremental: RemoteIncremental,
    /// Opt in to the verified, dependency-free Windows MSVC executable profile.
    pub remote_linking: bool,
    /// Strict keeps jobs with proc macros in their dependency closure local
    /// and bypasses result caching until their inputs can be verified.
    pub proc_macro_policy: ProcMacroPolicy,
    pub local_only: Vec<String>,
    pub sensitive: Vec<String>,
    /// Operator-approved extra files for exact package directories.
    pub extra_inputs: Vec<ExtraInputs>,
    /// Exact file allow-lists for whole-workspace submission. Machine-owned; no globs.
    pub remote_workspaces: Vec<RemoteWorkspace>,
    pub retain_blobs: bool,
    pub cache_max_gb: u64,
    /// The compile cache (DESIGN section 16, CF-28): store every successful
    /// eligible rustc result and reuse it here and on peers.
    pub cache: bool,
    /// Stable compiler paths and conservative registry result sharing (default on).
    pub cache_worktrees: bool,
    /// Size limit of the compile cache's own store, in GB (LRU eviction).
    pub cache_entries_max_gb: u64,
    /// Days of disuse before compile cache cleanup; zero disables age eviction.
    pub cache_max_age_days: u64,
    pub job_timeout_min: u64,
    pub forward_env: Vec<String>,
    /// Variable names this node accepts from submitters beyond cargo's own
    /// (their `forward_env`); empty by default (DESIGN sections 9 and 12, CF-19).
    pub accept_env: Vec<String>,
    /// Accept the variable names a submitter's build script declared with
    /// `rustc-env` (`JobSpec.build_env`). Default true: a submitter's build
    /// script already runs code on its own machine and the members of a farm
    /// trust each other (SECURITY.md); false makes every job that declares one
    /// run on its submitter (CF-25).
    pub accept_build_env: bool,
    /// Concurrent local rustc runs on this machine (default half the logical CPUs).
    pub local_slots: u32,
    /// Announce and browse via mDNS (tests set false).
    pub mdns: bool,
    /// Legacy remote preference; used only when `build_mode` is absent.
    pub prefer_remote: bool,
    /// Explicit mode overrides the legacy `prefer_remote` switch when present.
    pub build_mode: Option<BuildMode>,
    /// Adaptive local admission: maximum machine-wide CPU utilization.
    pub adaptive_cpu_percent: u8,
    /// Keep at least this much RAM (and at least 10% of total) free.
    pub adaptive_memory_reserve_mb: u64,
    /// Conservative per-compiler RAM budget, not a hard process limit.
    pub adaptive_job_memory_mb: u64,
}

/// A package-specific list from the submitting node's configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtraInputs {
    pub package: String,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteWorkspace {
    #[serde(default)]
    pub coordinators: Vec<String>,
    #[serde(default)]
    pub workers: bool,
    #[serde(default)]
    pub registry: bool,
    /// Exact sibling paths relative to the parent of root.
    #[serde(default)]
    pub external_files: Vec<String>,
    pub root: PathBuf,
    pub files: Vec<String>,
    /// Allow this approved snapshot and derived Cargo state to persist on the peer.
    #[serde(default)]
    pub retain: bool,
    /// Optional pin of the coordinator's verified installation fingerprint.
    pub environment: Option<String>,
}

pub use crabfarm_protocol::status::{BuildMode, ProcMacroPolicy};

/// Canonical serialized spelling and closest legacy preference for a build mode.
pub fn build_mode_config_values(mode: BuildMode) -> (String, bool) {
    let value = toml::Value::try_from(mode).expect("build mode serializes to TOML");
    (
        value.as_str().expect("build mode is a string").to_owned(),
        mode == BuildMode::PreferRemote,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteIncremental {
    Local,
    Strip,
}

impl Default for Config {
    fn default() -> Self {
        let slots = std::thread::available_parallelism().map_or(2, |n| {
            (n.get() / 2).max(1).min(crate::proto::MAX_JOBS as usize) as u32
        });
        Config {
            node_name: hostname(),
            listen: format!("0.0.0.0:{}", crate::proto::DEFAULT_PORT),
            slots,
            accept_remote_jobs: true,
            remote_build: false,
            peers: Vec::new(),
            auto_install: true,
            max_auto_toolchains: DEFAULT_MAX_AUTO_TOOLCHAINS,
            remote_incremental: RemoteIncremental::Local,
            remote_linking: false,
            proc_macro_policy: ProcMacroPolicy::Sandbox,
            local_only: Vec::new(),
            sensitive: Vec::new(),
            extra_inputs: Vec::new(),
            remote_workspaces: Vec::new(),
            retain_blobs: true,
            cache_max_gb: 20,
            cache: true,
            cache_worktrees: true,
            cache_entries_max_gb: 10,
            cache_max_age_days: 3,
            job_timeout_min: 30,
            forward_env: Vec::new(),
            accept_env: Vec::new(),
            accept_build_env: true,
            local_slots: slots,
            mdns: true,
            prefer_remote: false,
            build_mode: None,
            adaptive_cpu_percent: 85,
            adaptive_memory_reserve_mb: 1024,
            adaptive_job_memory_mb: 1024,
        }
    }
}

/// Shared bounds for file loading and administration editors.
pub fn validate_capacity(slots: u32, local_slots: u32) -> anyhow::Result<()> {
    anyhow::ensure!(
        slots <= crate::proto::MAX_JOBS,
        "Serving slots must be at most {}",
        crate::proto::MAX_JOBS
    );
    anyhow::ensure!(
        (1..=crate::proto::MAX_JOBS).contains(&local_slots),
        "Local slots must be between 1 and {}",
        crate::proto::MAX_JOBS
    );
    Ok(())
}
pub fn validate_cache_limits(entries_gb: u64, blobs_gb: u64) -> anyhow::Result<()> {
    anyhow::ensure!(
        entries_gb <= u64::MAX >> 30 && blobs_gb <= u64::MAX >> 30,
        "Cache limits are too large to express in bytes"
    );
    Ok(())
}

impl Config {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_capacity(self.slots, self.local_slots)?;
        validate_cache_limits(self.cache_entries_max_gb, self.cache_max_gb)?;
        anyhow::ensure!(
            (1..=100).contains(&self.adaptive_cpu_percent),
            "adaptive_cpu_percent must be between 1 and 100"
        );
        anyhow::ensure!(
            self.adaptive_job_memory_mb > 0,
            "adaptive_job_memory_mb must be positive"
        );
        let style = crabfarm_protocol::paths::host_style();
        let mut packages = Vec::new();
        anyhow::ensure!(
            self.extra_inputs.len() <= 64,
            "extra_inputs supports at most 64 packages"
        );
        for entry in &self.extra_inputs {
            let parse = |path: &str| {
                (path.len() <= 4096 && Path::new(path).is_absolute())
                    .then(|| crate::proto::ClientPath::parse(style, path))
                    .flatten()
            };
            let package = parse(&entry.package).ok_or_else(|| {
                anyhow::anyhow!(
                    "extra_inputs package must be an absolute local path (at most 4096 bytes)"
                )
            })?;
            anyhow::ensure!(
                package != package.root(),
                "extra_inputs package cannot be a filesystem root"
            );
            anyhow::ensure!(
                !packages
                    .iter()
                    .any(|p: &crate::proto::ClientPath| p.starts_with(&package)
                        && package.starts_with(p)),
                "duplicate extra_inputs package"
            );
            packages.push(package);
            anyhow::ensure!(
                (1..=64).contains(&entry.files.len()),
                "extra_inputs supports 1 to 64 files per package"
            );
            anyhow::ensure!(
                entry.files.iter().all(|path| parse(path).is_some()),
                "extra_inputs files must be absolute local paths (at most 4096 bytes each)"
            );
        }
        Ok(())
    }
    pub fn build_mode(&self) -> BuildMode {
        self.build_mode.unwrap_or_else(|| self.prefer_remote.into())
    }
    /// Load `<data>/config.toml`; defaults when the file does not exist.
    pub fn load(data_dir: &Path) -> anyhow::Result<Config> {
        let path = data_dir.join("config.toml");
        match std::fs::read_to_string(&path) {
            Ok(s) => {
                let cfg: Config = toml::from_str(&s)?;
                cfg.validate()?;
                Ok(cfg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Remove only the obsolete top-level Remote Build flags from a valid config.
    /// Do not create a file or rewrite a config that is already migrated.
    pub fn remove_legacy_remote_build_flags(data_dir: &Path) -> anyhow::Result<()> {
        const KEYS: [&str; 3] = [
            "remote_build_retain",
            "remote_build_registry",
            "remote_build_workers",
        ];
        let path = data_dir.join("config.toml");
        let read = || match std::fs::read_to_string(&path) {
            Ok(text) => Ok(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(error),
        };
        let document: toml_edit::DocumentMut = read()?.parse()?;
        if !KEYS.iter().any(|key| document.contains_key(key)) {
            return Ok(());
        }

        let _lock = crate::settings_lock::SettingsLock::acquire(data_dir)?;
        let text = read()?;
        toml::from_str::<Config>(&text)?.validate()?;
        let mut document: toml_edit::DocumentMut = text.parse()?;
        let mut changed = false;
        for key in KEYS {
            changed |= document.remove(key).is_some();
        }
        if changed {
            crate::secfile::write_private(&path, document.to_string().as_bytes())?;
        }
        Ok(())
    }
}

/// Data directory: `CRABFARM_HOME` if set (tests, multiple nodes on one
/// machine), else the platform data dir (`%APPDATA%\tanynguyen97\crabfarm\data`,
/// `~/Library/Application Support/dev.tanynguyen97.crabfarm`, `~/.local/share/crabfarm`).
pub fn data_dir() -> anyhow::Result<PathBuf> {
    if let Some(p) = std::env::var_os("CRABFARM_HOME") {
        return Ok(PathBuf::from(p));
    }
    let dirs = default_project_dirs()?;
    Ok(dirs.data_dir().to_path_buf())
}

fn default_project_dirs() -> anyhow::Result<directories::ProjectDirs> {
    directories::ProjectDirs::from("dev", "tanynguyen97", "crabfarm")
        .ok_or_else(|| anyhow::anyhow!("no home directory"))
}

fn hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "node".to_string())
}

#[cfg(test)]
mod tests;
