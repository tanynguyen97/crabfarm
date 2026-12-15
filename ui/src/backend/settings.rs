use super::Reply;

fn settings_reply(outcome: crabfarm::settings::SettingsTransactionOutcome) -> Reply {
    match outcome {
        crabfarm::settings::SettingsTransactionOutcome::Applied => {
            Reply::Done("Settings applied. Active builds continue.")
        }
        crabfarm::settings::SettingsTransactionOutcome::SavedForNextStart => {
            Reply::Done("Settings saved for the next node start.")
        }
        crabfarm::settings::SettingsTransactionOutcome::SavedButUnconfirmed(_) => Reply::Done(
            "Settings saved, but the node could not apply them. Check that the UI and node are up to date, then retry Apply.",
        ),
    }
}

pub(super) fn build_mode(
    dir: &std::path::Path,
    mode: crabfarm::config::BuildMode,
) -> anyhow::Result<Reply> {
    Ok(settings_reply(crabfarm::settings::update_build_mode(
        dir, mode,
    )?))
}

pub(super) fn proc_macro_policy(
    dir: &std::path::Path,
    policy: crabfarm::config::ProcMacroPolicy,
) -> anyhow::Result<Reply> {
    Ok(settings_reply(
        crabfarm::settings::update_proc_macro_policy(dir, policy)?,
    ))
}

pub(super) fn cache(
    dir: &std::path::Path,
    settings: crabfarm::settings::CacheSettings,
) -> anyhow::Result<Reply> {
    Ok(settings_reply(crabfarm::settings::update_cache(
        dir, settings,
    )?))
}

pub(super) fn capacity(
    dir: &std::path::Path,
    slots: u32,
    local_slots: u32,
    accepting: bool,
) -> anyhow::Result<Reply> {
    Ok(settings_reply(crabfarm::settings::update_capacity(
        dir,
        slots,
        local_slots,
        accepting,
    )?))
}

pub(super) fn remote_build(
    dir: &std::path::Path,
    settings: crabfarm::settings::RemoteBuildSettings,
) -> anyhow::Result<Reply> {
    let _outcome = crabfarm::settings::update_remote_build(dir, settings)?;
    Ok(Reply::Done(
        "Remote Build coordinator settings saved for the next node start. Restart the node to apply them.",
    ))
}

#[cfg(test)]
mod tests;
