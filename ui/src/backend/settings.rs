use super::Reply;

fn settings_reply(result: anyhow::Result<crabfarm::settings::ApplyOutcome>) -> Reply {
    match result {
        Ok(crabfarm::settings::ApplyOutcome::Applied) => {
            Reply::Done("Settings applied. Active builds continue.")
        }
        Ok(crabfarm::settings::ApplyOutcome::SavedForNextStart) => {
            Reply::Done("Settings saved for the next node start.")
        }
        Err(_) => Reply::Done(
            "Settings saved, but the node could not apply them. Check that the UI and node are up to date, then retry Apply.",
        ),
    }
}

pub(super) fn build_mode(
    dir: &std::path::Path,
    mode: crabfarm::config::BuildMode,
) -> anyhow::Result<Reply> {
    crabfarm::settings::administrative_operation(dir, || {
        crabfarm::settings::set_build_mode(dir, mode)?;
        Ok(settings_reply(crabfarm::settings::apply_build_mode(
            dir, mode,
        )))
    })?
}

pub(super) fn proc_macro_policy(
    dir: &std::path::Path,
    policy: crabfarm::config::ProcMacroPolicy,
) -> anyhow::Result<Reply> {
    crabfarm::settings::administrative_operation(dir, || {
        crabfarm::settings::set_proc_macro_policy(dir, policy)?;
        Ok(settings_reply(crabfarm::settings::apply_proc_macro_policy(
            dir, policy,
        )))
    })?
}

pub(super) fn cache(
    dir: &std::path::Path,
    settings: crabfarm::settings::CacheSettings,
) -> anyhow::Result<Reply> {
    crabfarm::settings::administrative_operation(dir, || {
        crabfarm::settings::set_cache(dir, settings)?;
        Ok(settings_reply(crabfarm::settings::apply_cache(
            dir, settings,
        )))
    })?
}

pub(super) fn capacity(
    dir: &std::path::Path,
    slots: u32,
    local_slots: u32,
    accepting: bool,
) -> anyhow::Result<Reply> {
    crabfarm::settings::administrative_operation(dir, || {
        crabfarm::settings::set_capacity(dir, slots, local_slots, accepting)?;
        Ok(settings_reply(crabfarm::settings::apply_capacity(
            dir,
            slots,
            local_slots,
            accepting,
        )))
    })?
}
