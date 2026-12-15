use super::*;

#[test]
fn unconfirmed_settings_preserve_saved_warning_and_refresh_completion() {
    let reply = settings_reply(
        crabfarm::settings::SettingsTransactionOutcome::SavedButUnconfirmed(anyhow::anyhow!(
            "fixture"
        )),
    );
    assert!(matches!(
        reply,
        Reply::Done(
            "Settings saved, but the node could not apply them. Check that the UI and node are up to date, then retry Apply."
        )
    ));
}

#[test]
fn confirmed_and_offline_outcomes_keep_existing_completion_messages() {
    use crabfarm::settings::SettingsTransactionOutcome;
    assert!(matches!(
        settings_reply(SettingsTransactionOutcome::Applied),
        Reply::Done("Settings applied. Active builds continue.")
    ));
    assert!(matches!(
        settings_reply(SettingsTransactionOutcome::SavedForNextStart),
        Reply::Done("Settings saved for the next node start.")
    ));
}

#[test]
fn persistence_failure_is_not_presented_as_saved() {
    let fixture = SettingsTestDir::new();
    let dir = &fixture.0;
    std::fs::write(dir.join("config.toml"), "slots = 'invalid'\n").unwrap();
    assert!(build_mode(dir, crabfarm::config::BuildMode::Adaptive).is_err());
    assert!(proc_macro_policy(dir, crabfarm::config::ProcMacroPolicy::Strict).is_err());
    assert!(
        cache(
            dir,
            crabfarm::settings::CacheSettings::from(&crabfarm::config::Config::default())
        )
        .is_err()
    );
    assert!(capacity(dir, 3, 2, false).is_err());
    assert!(remote_build(dir, (&crabfarm::config::Config::default()).into()).is_err());
}

#[test]
fn coordinator_save_reports_restart_instead_of_live_apply() {
    let fixture = SettingsTestDir::new();
    let settings = crabfarm::settings::RemoteBuildSettings {
        remote_build: true,
        remote_build_retain: false,
        remote_build_registry: true,
    };
    assert!(matches!(
        remote_build(&fixture.0, settings).unwrap(),
        Reply::Done(message) if message.contains("Restart the node")
    ));
    let saved = crabfarm::config::Config::load(&fixture.0).unwrap();
    assert_eq!(
        crabfarm::settings::RemoteBuildSettings::from(&saved),
        settings
    );
}

struct SettingsTestDir(std::path::PathBuf);

impl SettingsTestDir {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        for attempt in 0..100 {
            let path = std::env::temp_dir().join(format!(
                "crabfarm-settings-{}-{nonce}-{attempt}",
                std::process::id()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create settings test directory: {error}"),
            }
        }
        panic!("could not create a unique settings test directory");
    }
}

impl Drop for SettingsTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
