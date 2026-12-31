//! Local node settings shared by administration clients.
use std::path::Path;

/// Serialize a supported administrative save, reload and confirmation operation.
pub fn administrative_operation<T>(dir: &Path, operation: impl FnOnce() -> T) -> anyhow::Result<T> {
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("settings-operation.lock"))?;
    file.lock()?;
    Ok(operation())
}

/// Persist the scheduling preference; call `apply` to update a running node.
pub fn set_prefer_remote(dir: &Path, enabled: bool) -> anyhow::Result<()> {
    set_build_mode(dir, enabled.into())
}

/// The result of a save, live reload, and active-value confirmation transaction.
///
/// An `Err` from a transaction means that persistence did not complete. Once the
/// configuration is saved, reload or confirmation failures are represented by
/// `SavedButUnconfirmed` so callers cannot report an unapplied change as an
/// ordinary operation failure.
#[derive(Debug)]
#[must_use = "present whether settings were applied or only saved"]
pub enum SettingsTransactionOutcome {
    Applied,
    SavedForNextStart,
    SavedButUnconfirmed(anyhow::Error),
}

impl From<ApplyOutcome> for SettingsTransactionOutcome {
    fn from(outcome: ApplyOutcome) -> Self {
        match outcome {
            ApplyOutcome::Applied => Self::Applied,
            ApplyOutcome::SavedForNextStart => Self::SavedForNextStart,
        }
    }
}

fn transaction(
    dir: &Path,
    save: impl FnOnce() -> anyhow::Result<()>,
    apply: impl FnOnce() -> anyhow::Result<ApplyOutcome>,
) -> anyhow::Result<SettingsTransactionOutcome> {
    administrative_operation(dir, || {
        save()?;
        Ok(match apply() {
            Ok(outcome) => outcome.into(),
            Err(error) => SettingsTransactionOutcome::SavedButUnconfirmed(error),
        })
    })?
}

/// Save and apply a build mode while holding the administrative lock through
/// the reload and active-value confirmation.
pub fn update_build_mode(
    dir: &Path,
    mode: crate::config::BuildMode,
) -> anyhow::Result<SettingsTransactionOutcome> {
    transaction(
        dir,
        || set_build_mode(dir, mode),
        || apply_build_mode(dir, mode),
    )
}

/// Save and apply the proc-macro policy while holding the administrative lock
/// through the reload and active-value confirmation.
pub fn update_proc_macro_policy(
    dir: &Path,
    policy: crate::config::ProcMacroPolicy,
) -> anyhow::Result<SettingsTransactionOutcome> {
    transaction(
        dir,
        || set_proc_macro_policy(dir, policy),
        || apply_proc_macro_policy(dir, policy),
    )
}

/// Save and apply cache settings while holding the administrative lock through
/// the reload and active-value confirmation.
pub fn update_cache(
    dir: &Path,
    settings: CacheSettings,
) -> anyhow::Result<SettingsTransactionOutcome> {
    transaction(
        dir,
        || set_cache(dir, settings),
        || apply_cache(dir, settings),
    )
}

/// Save and apply capacity while holding the administrative lock through the
/// reload and active-value confirmation.
pub fn update_capacity(
    dir: &Path,
    slots: u32,
    local_slots: u32,
    accepting: bool,
) -> anyhow::Result<SettingsTransactionOutcome> {
    transaction(
        dir,
        || set_capacity(dir, slots, local_slots, accepting),
        || apply_capacity(dir, slots, local_slots, accepting),
    )
}

/// Save a mode without restarting the node, preserving unrelated TOML and comments.
/// Synchronize the legacy switch so older binaries retain the closest behavior.
pub fn set_build_mode(dir: &Path, mode: crate::config::BuildMode) -> anyhow::Result<()> {
    save(dir, |document| {
        write_mode(document, mode);
    })
}

fn write_mode(document: &mut toml_edit::DocumentMut, mode: crate::config::BuildMode) {
    let (spelling, legacy) = crate::config::build_mode_config_values(mode);
    let mut value = toml_edit::Value::from(legacy);
    if let Some(previous) = document
        .get("prefer_remote")
        .and_then(|item| item.as_value())
    {
        *value.decor_mut() = previous.decor().clone();
    }
    document["prefer_remote"] = toml_edit::Item::Value(value);
    let mut value = toml_edit::Value::from(spelling);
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
    pub cache_max_age_days: u64,
}

impl From<&crate::config::Config> for CacheSettings {
    fn from(config: &crate::config::Config) -> Self {
        Self {
            cache: config.cache,
            retain_blobs: config.retain_blobs,
            cache_worktrees: config.cache_worktrees,
            cache_entries_max_gb: config.cache_entries_max_gb,
            cache_max_gb: config.cache_max_gb,
            cache_max_age_days: config.cache_max_age_days,
        }
    }
}

impl CacheSettings {
    pub fn validate(&self) -> anyhow::Result<()> {
        crate::config::validate_cache_limits(self.cache_entries_max_gb, self.cache_max_gb)?;
        anyhow::ensure!(
            self.cache_max_age_days <= i64::MAX as u64,
            "Cache age is too large"
        );
        Ok(())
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
            "cache_max_age_days",
            (settings.cache_max_age_days as i64).into(),
        );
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
    verify(dir, |active| active.proc_macro_policy == Some(expected))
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

pub fn save_esbuild_tool(
    dir: &Path,
    tool: &crate::config::EsbuildToolConfig,
) -> anyhow::Result<()> {
    save(dir, |document| {
        if !document
            .get("esbuild_tools")
            .is_some_and(|item| item.is_array_of_tables())
        {
            document["esbuild_tools"] =
                toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
        }
        let array = document["esbuild_tools"]
            .as_array_of_tables_mut()
            .expect("esbuild_tools array of tables");
        let mut table = toml_edit::Table::new();
        table["path"] = toml_edit::value(tool.path.to_string_lossy().into_owned());
        table["version"] = toml_edit::value(tool.version.as_str());
        table["blake3"] = toml_edit::value(tool.blake3.as_str());
        if let Some(existing) = array.iter_mut().find(|item| {
            item.get("version").and_then(|v| v.as_str()) == Some(tool.version.as_str())
        }) {
            existing["path"] = table["path"].clone();
            existing["version"] = table["version"].clone();
            existing["blake3"] = table["blake3"].clone();
        } else {
            array.push(table);
        }
    })
}

pub fn remove_esbuild_tool(dir: &Path, version: &str) -> anyhow::Result<bool> {
    let mut removed = false;
    save(dir, |document| {
        let Some(array) = document
            .get_mut("esbuild_tools")
            .and_then(|item| item.as_array_of_tables_mut())
        else {
            return;
        };
        let mut index = 0;
        while index < array.len() {
            let matches = array
                .get(index)
                .and_then(|item| item.get("version"))
                .and_then(|v| v.as_str())
                == Some(version);
            if matches {
                array.remove(index);
                removed = true;
            } else {
                index += 1;
            }
        }
    })?;
    Ok(removed)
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
    verify(dir, |active| active.cache_policy() == Some(expected))
}

pub fn apply_build_mode(
    dir: &Path,
    expected: crate::config::BuildMode,
) -> anyhow::Result<ApplyOutcome> {
    verify(dir, |active| active.build_mode == Some(expected))
}

pub fn apply_capacity(
    dir: &Path,
    slots: u32,
    local_slots: u32,
    accepting: bool,
) -> anyhow::Result<ApplyOutcome> {
    verify(dir, |active| {
        active.slots == slots
            && active.accepting == accepting
            && active.local_slots == Some(local_slots)
    })
}

fn verify(
    dir: &Path,
    confirmed: impl FnOnce(crate::status::ActiveSettings) -> bool,
) -> anyhow::Result<ApplyOutcome> {
    let outcome = apply(dir)?;
    if outcome == ApplyOutcome::Applied {
        anyhow::ensure!(
            crate::status::query_status(dir)
                .is_some_and(|reply| confirmed(reply.active_settings())),
            "Settings saved, but their active values could not be confirmed"
        );
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests;
