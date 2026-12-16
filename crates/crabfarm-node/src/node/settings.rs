//! Runtime settings that can be reloaded through authenticated local IPC.
use super::{Node, lock};
use crate::config::{BuildMode, Config};

#[derive(Clone, Copy)]
pub(crate) struct RuntimeSettings {
    pub slots: u32,
    pub local_slots: u32,
    pub accept_remote_jobs: bool,
    pub build_mode: BuildMode,
    pub proc_macro_policy: crate::config::ProcMacroPolicy,
    pub adaptive_cpu_percent: u8,
    pub adaptive_memory_reserve_mb: u64,
    pub adaptive_job_memory_mb: u64,
    pub cache: bool,
    pub retain_blobs: bool,
    pub cache_worktrees: bool,
    pub cache_max_gb: u64,
    pub cache_entries_max_gb: u64,
    pub cache_max_age_days: u64,
    pub remote_build: bool,
}

impl RuntimeSettings {
    /// Hosting admits two complete builds, independent of compiler slots.
    pub(crate) fn remote_build_slots(&self) -> u32 {
        if self.remote_build { 2 } else { 0 }
    }
}

impl From<&Config> for RuntimeSettings {
    fn from(config: &Config) -> Self {
        Self {
            slots: config.slots,
            local_slots: config.local_slots.max(1),
            accept_remote_jobs: config.accept_remote_jobs,
            build_mode: config.build_mode(),
            proc_macro_policy: config.proc_macro_policy,
            adaptive_cpu_percent: config.adaptive_cpu_percent,
            adaptive_memory_reserve_mb: config.adaptive_memory_reserve_mb,
            adaptive_job_memory_mb: config.adaptive_job_memory_mb,
            cache: config.cache,
            retain_blobs: config.retain_blobs,
            cache_worktrees: config.cache_worktrees,
            cache_max_gb: config.cache_max_gb,
            cache_entries_max_gb: config.cache_entries_max_gb,
            cache_max_age_days: config.cache_max_age_days,
            remote_build: config.remote_build,
        }
    }
}

pub(super) fn load_node_config(dir: &std::path::Path) -> anyhow::Result<Config> {
    let config = Config::load(dir)?;
    if Config::remove_legacy_remote_build_flags(dir).is_err() {
        // A read-only config is still usable; obsolete keys have no effect.
        // Do not print parse errors, which can contain config contents.
        tracing::warn!("could not remove obsolete Remote Build flags from config.toml");
    }
    Ok(config)
}

impl Node {
    pub(crate) fn settings(&self) -> RuntimeSettings {
        *lock(&self.live_settings)
    }

    pub(crate) fn try_reserve_remote_build(&self) -> anyhow::Result<Option<super::CapacityPermit>> {
        // Use the same lock order as reload: the hosting decision and slot
        // limit must come from the same published configuration.
        let live = lock(&self.live_settings);
        anyhow::ensure!(
            live.remote_build,
            "coordinator has not opted in: on that machine, enable Host Remote Builds under Settings > Builds and Apply (remote_build = true), or select another peer"
        );
        Ok(self.remote_build_sem.try_acquire())
    }

    pub(crate) fn reload_settings(&self) -> anyhow::Result<()> {
        // Serialize read and publish, so overlapping requests cannot publish
        // an older file after a newer one. Allocate before changing admission.
        let _reload = lock(&self.settings_reload);
        let saved = RuntimeSettings::from(&load_node_config(&self.data_dir)?);
        let cache = self.cache_store();
        let opened = if saved.cache && saved.retain_blobs && cache.is_none() {
            self.id
                .cache_key
                .map(|key| {
                    crate::ccache::Ccache::open(&self.data_dir, &key, saved.cache_entries_max_gb)
                        .map(std::sync::Arc::new)
                })
                .transpose()?
        } else {
            None
        };
        let mut live = lock(&self.live_settings);
        if live.slots != saved.slots {
            self.jobserver.resize(saved.slots)?;
        }
        let cache_changed = live.cache_max_gb != saved.cache_max_gb
            || live.cache_worktrees != saved.cache_worktrees
            || live.cache_entries_max_gb != saved.cache_entries_max_gb
            || live.cache_max_age_days != saved.cache_max_age_days
            || live.retain_blobs != saved.retain_blobs
            || live.remote_build != saved.remote_build;
        if let Some(cache) = opened {
            *self.ccache.write().unwrap_or_else(|e| e.into_inner()) = Some(cache);
        }
        *live = saved;
        let remote_build_slots = saved.remote_build_slots();
        self.local_sem.resize(saved.local_slots);
        self.remote_build_sem.resize(remote_build_slots);
        drop(live);
        if cache_changed {
            self.cache_maintenance.notify_one();
        }
        self.settings_changed.notify_waiters();
        self.status_changed();
        Ok(())
    }

    /// Retain an opened cache across on/off changes; callers hold a stable Arc
    /// while performing disk I/O without blocking policy updates.
    pub(crate) fn cache_store(&self) -> Option<std::sync::Arc<crate::ccache::Ccache>> {
        self.ccache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn active_cache(&self) -> Option<std::sync::Arc<crate::ccache::Ccache>> {
        let settings = self.settings();
        (settings.cache && settings.retain_blobs)
            .then(|| self.cache_store())
            .flatten()
    }
}
