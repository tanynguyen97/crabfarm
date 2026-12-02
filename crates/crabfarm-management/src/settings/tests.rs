use super::*;
use crate::config::Config;

#[test]
fn all_modes_round_trip_and_override_legacy_remote_preference() {
    use crate::config::BuildMode;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), "prefer_remote = true\n").unwrap();
    for mode in [
        BuildMode::PreferLocal,
        BuildMode::PreferRemote,
        BuildMode::Automatic,
        BuildMode::Adaptive,
    ] {
        set_build_mode(dir.path(), mode).unwrap();
        let config = Config::load(dir.path()).unwrap();
        assert_eq!(config.build_mode(), mode);
        assert_eq!(config.prefer_remote, mode == BuildMode::PreferRemote);
    }
}

#[test]
fn scheduling_preference_is_saved_both_ways_without_changing_other_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "# capacity\nlocal_slots = 3\nprefer_remote = false # scheduling\nfuture_setting = 'keep'\n").unwrap();
    for enabled in [true, false] {
        set_prefer_remote(dir.path(), enabled).unwrap();
        let config = Config::load(dir.path()).unwrap();
        assert_eq!(config.prefer_remote, enabled);
        assert_eq!(config.local_slots, 3);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# capacity"));
        assert!(text.contains("# scheduling"));
        assert!(text.contains("future_setting = 'keep'"));
    }
}

#[test]
fn missing_config_is_created_and_invalid_config_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    set_prefer_remote(dir.path(), true).unwrap();
    assert!(Config::load(dir.path()).unwrap().prefer_remote);
    let path = dir.path().join("config.toml");
    for text in ["broken = [", "local_slots = 'invalid'"] {
        std::fs::write(&path, text).unwrap();
        assert!(set_prefer_remote(dir.path(), false).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
}
