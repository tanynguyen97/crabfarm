//! Local node settings shared by administration clients.
use std::path::Path;

/// Persist the scheduling preference; call `apply` to update a running node.
pub fn set_prefer_remote(dir: &Path, enabled: bool) -> anyhow::Result<()> {
    set_build_mode(dir, enabled.into())
}

/// Save a mode without restarting the node, preserving unrelated TOML and comments.
/// Synchronize the legacy switch so older binaries retain the closest behavior.
pub fn set_build_mode(dir: &Path, mode: crate::config::BuildMode) -> anyhow::Result<()> {
    save(dir, |document| {
        write_mode(document, mode);
    })
}

fn write_mode(document: &mut toml_edit::DocumentMut, mode: crate::config::BuildMode) {
    let mut value = toml_edit::Value::from(mode == crate::config::BuildMode::PreferRemote);
    if let Some(previous) = document
        .get("prefer_remote")
        .and_then(|item| item.as_value())
    {
        *value.decor_mut() = previous.decor().clone();
    }
    document["prefer_remote"] = toml_edit::Item::Value(value);
    let mut value = toml_edit::Value::from(match mode {
        crate::config::BuildMode::Automatic => "automatic",
        crate::config::BuildMode::PreferRemote => "prefer_remote",
        crate::config::BuildMode::PreferLocal => "prefer_local",
        crate::config::BuildMode::Adaptive => "adaptive",
    });
    if let Some(previous) = document.get("build_mode").and_then(|item| item.as_value()) {
        *value.decor_mut() = previous.decor().clone();
    }
    document["build_mode"] = toml_edit::Item::Value(value);
}

/// Save capacity without changing unrelated fields or comments.
pub fn set_capacity(
    dir: &Path,
    slots: u32,
    local_slots: u32,
    accepting: bool,
) -> anyhow::Result<()> {
    crate::config::validate_capacity(slots, local_slots)?;
    save(dir, |document| {
        set_value(document, "slots", i64::from(slots).into());
        set_value(document, "local_slots", i64::from(local_slots).into());
        set_value(document, "accept_remote_jobs", accepting.into());
    })
}

/// Cache policy edited together by administration clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheSettings {
    pub cache: bool,
    pub retain_blobs: bool,
    pub cache_worktrees: bool,
    pub cache_entries_max_gb: u64,
    pub cache_max_gb: u64,
}

impl From<&crate::config::Config> for CacheSettings {
    fn from(config: &crate::config::Config) -> Self {
        Self {
            cache: config.cache,
            retain_blobs: config.retain_blobs,
            cache_worktrees: config.cache_worktrees,
            cache_entries_max_gb: config.cache_entries_max_gb,
            cache_max_gb: config.cache_max_gb,
        }
    }
}

impl CacheSettings {
    pub fn validate(&self) -> anyhow::Result<()> {
        crate::config::validate_cache_limits(self.cache_entries_max_gb, self.cache_max_gb)
    }
}

/// Persist the cache policy, preserving unrelated TOML fields and comments.
pub fn set_cache(dir: &Path, settings: CacheSettings) -> anyhow::Result<()> {
    settings.validate()?;
    save(dir, |document| {
        set_value(document, "cache", settings.cache.into());
        set_value(document, "retain_blobs", settings.retain_blobs.into());
        set_value(document, "cache_worktrees", settings.cache_worktrees.into());
        set_value(
            document,
            "cache_entries_max_gb",
            (settings.cache_entries_max_gb as i64).into(),
        );
        set_value(
            document,
            "cache_max_gb",
            (settings.cache_max_gb as i64).into(),
        );
    })
}

/// Save the proc-macro input policy without changing other settings.
pub fn set_proc_macro_policy(
    dir: &Path,
    policy: crate::config::ProcMacroPolicy,
) -> anyhow::Result<()> {
    save(dir, |document| {
        set_value(
            document,
            "proc_macro_policy",
            match policy {
                crate::config::ProcMacroPolicy::Sandbox => "sandbox",
                crate::config::ProcMacroPolicy::Strict => "strict",
            }
            .into(),
        )
    })
}

/// Confirm live policy support rather than accepting an older node's partial reload.
pub fn apply_proc_macro_policy(
    dir: &Path,
    expected: crate::config::ProcMacroPolicy,
) -> anyhow::Result<ApplyOutcome> {
    let outcome = apply(dir)?;
    if outcome == ApplyOutcome::Applied {
        let Some(crate::proto::Message::FarmStatus { counters, .. }) =
            crate::cargo_cmd::query_status(dir)
        else {
            anyhow::bail!("Proc-macro policy saved, but its active value could not be confirmed");
        };
        anyhow::ensure!(
            counters
                .iter()
                .any(|(key, value)| key == "proc_macro_strict"
                    && *value == u64::from(expected == crate::config::ProcMacroPolicy::Strict)),
            "Proc-macro policy saved, but the active node did not report it"
        );
    }
    Ok(outcome)
}

fn set_value(document: &mut toml_edit::DocumentMut, key: &str, mut value: toml_edit::Value) {
    if let Some(previous) = document.get(key).and_then(|item| item.as_value()) {
        *value.decor_mut() = previous.decor().clone();
    }
    document[key] = toml_edit::Item::Value(value);
}

fn save(dir: &Path, edit: impl FnOnce(&mut toml_edit::DocumentMut)) -> anyhow::Result<()> {
    let _lock = crabfarm_platform::settings_lock::SettingsLock::acquire(dir)?;
    let path = dir.join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let config: crate::config::Config = toml::from_str(&text)?;
    config.validate()?;
    let mut document: toml_edit::DocumentMut = text.parse()?;
    edit(&mut document);
    let text = document.to_string();
    let config: crate::config::Config = toml::from_str(&text)?;
    config.validate()?;
    crate::secfile::write_private(&path, text.as_bytes())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    Applied,
    SavedForNextStart,
}

/// Request and await an acknowledgement; a failed live update is never success.
pub fn apply(dir: &Path) -> anyhow::Result<ApplyOutcome> {
    if !crate::daemon::node_running(dir) {
        return Ok(ApplyOutcome::SavedForNextStart);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                let mut conn = crate::ipc::connect(dir).await?;
                conn.send(&crate::proto::Message::ReloadSettings).await?;
                match conn.recv().await? {
                    Some(crate::proto::Message::SettingsReloaded) => Ok(ApplyOutcome::Applied),
                    _ => {
                        anyhow::bail!("Settings saved, but the node did not acknowledge the update")
                    }
                }
            })
            .await?
        })
}

/// Cache reload support is confirmed by the active counters, including on
/// older protocol-compatible nodes that only reload scheduling settings.
pub fn apply_cache(dir: &Path, expected: CacheSettings) -> anyhow::Result<ApplyOutcome> {
    verify(dir, |status| {
        [
            ("cache_configured", u64::from(expected.cache)),
            ("retain_blobs", u64::from(expected.retain_blobs)),
            ("cache_worktrees", u64::from(expected.cache_worktrees)),
            ("cache_entries_max_gb", expected.cache_entries_max_gb),
            ("cache_max_gb", expected.cache_max_gb),
        ]
        .into_iter()
        .all(|(key, value)| status.counter(key) == Some(value))
    })
}

pub fn apply_build_mode(
    dir: &Path,
    expected: crate::config::BuildMode,
) -> anyhow::Result<ApplyOutcome> {
    verify(dir, |status| {
        status.counter("build_mode") == Some(expected.code())
    })
}

pub fn apply_capacity(
    dir: &Path,
    slots: u32,
    local_slots: u32,
    accepting: bool,
) -> anyhow::Result<ApplyOutcome> {
    verify(dir, |status| {
        status.local.slots_total == slots
            && status.local.accepting == accepting
            && status.counter("local_slots") == Some(u64::from(local_slots))
    })
}

fn verify(
    dir: &Path,
    confirmed: impl FnOnce(&crate::status::StatusReply) -> bool,
) -> anyhow::Result<ApplyOutcome> {
    let outcome = apply(dir)?;
    if outcome == ApplyOutcome::Applied {
        anyhow::ensure!(
            crate::status::query_status(dir)
                .as_ref()
                .is_some_and(confirmed),
            "Settings saved, but their active values could not be confirmed"
        );
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests;
