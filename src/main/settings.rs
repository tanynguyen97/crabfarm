//! CLI views of saved and live node settings.

use super::cli::SettingsCmd;
use crabfarm_management::{config, settings, status};
use serde_json::{Value, json};

const REMOTE_BUILD_RETIRED: &str = "`crabfarm settings remote-build` is retired; remove `remote_build` from config.toml manually. For Rust compiler assistance, use `crabfarm settings capacity` to set `accept_remote_jobs` with `--accept-remote`";

pub(super) fn run(cmd: SettingsCmd) -> anyhow::Result<i32> {
    use SettingsCmd::*;
    if matches!(cmd, RemoteBuild { .. }) {
        anyhow::bail!(REMOTE_BUILD_RETIRED);
    }
    let home = config::data_dir()?;
    let outcome = match cmd {
        Show { json } => {
            let (cfg, retired) = config::Config::load_with_retired_settings(&home)?;
            if !retired.is_empty() {
                eprintln!("{}", config::retired_settings_guidance(&retired));
            }
            let saved = json!({
                "build_mode": cfg.build_mode(), "proc_macro_policy": cfg.proc_macro_policy,
                "slots": cfg.slots,
                "local_slots": cfg.local_slots, "accept_remote_jobs": cfg.accept_remote_jobs,
                "cache": cfg.cache, "retain_blobs": cfg.retain_blobs,
                "cache_worktrees": cfg.cache_worktrees, "cache_max_gb": cfg.cache_max_gb,
                "cache_entries_max_gb": cfg.cache_entries_max_gb,
                "cache_max_age_days": cfg.cache_max_age_days,
            });
            let active = status::query_status(&home).map(|reply| {
                let s = reply.active_settings();
                json!({
                    "build_mode": s.build_mode, "proc_macro_policy": s.proc_macro_policy,
                    "slots": s.slots,
                    "local_slots": s.local_slots, "accept_remote_jobs": s.accepting,
                    "cache": s.cache, "retain_blobs": s.retain_blobs,
                    "cache_worktrees": s.cache_worktrees, "cache_max_gb": s.cache_max_gb,
                    "cache_entries_max_gb": s.cache_entries_max_gb,
                    "cache_max_age_days": s.cache_max_age_days,
                })
            });
            if json {
                println!("{}", json!({"saved": saved, "active": active}));
            } else {
                println!("{:<23}  {:<15}  ACTIVE", "SETTING", "SAVED");
                for (key, value) in saved.as_object().expect("settings object") {
                    let live = active
                        .as_ref()
                        .and_then(|a| a.get(key))
                        .unwrap_or(&Value::Null);
                    let display = |v: &Value| match v {
                        Value::Null => "unknown".into(),
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    println!("{key:<23}  {:<15}  {}", display(value), display(live));
                }
            }
            return Ok(0);
        }
        BuildMode { mode } => settings::update_build_mode(&home, mode.into())?,
        ProcMacroPolicy { policy } => settings::update_proc_macro_policy(&home, policy.into())?,
        RemoteBuild { .. } => unreachable!(),
        Capacity {
            slots,
            local_slots,
            accept_remote,
        } => settings::update_capacity(&home, slots, local_slots, accept_remote)?,
        Cache {
            enabled,
            retain_blobs,
            worktrees,
            entries_max_gb,
            max_gb,
            max_age_days,
        } => settings::update_cache(
            &home,
            settings::CacheSettings {
                cache: enabled,
                retain_blobs,
                cache_worktrees: worktrees,
                cache_entries_max_gb: entries_max_gb,
                cache_max_gb: max_gb,
                cache_max_age_days: max_age_days,
            },
        )?,
    };
    use settings::SettingsTransactionOutcome::*;
    match outcome {
        Applied => println!("Settings applied. Active builds continue."),
        SavedForNextStart => println!("Settings saved for the next node start."),
        SavedButUnconfirmed(_) => anyhow::bail!(
            "settings saved, but live values could not be confirmed; check `crabfarm settings show` and the node version"
        ),
    }
    Ok(0)
}
