use super::*;

#[test]
fn explicit_build_mode_overrides_legacy_preference_and_legacy_files_still_work() {
    for (text, expected) in [
        ("", BuildMode::Automatic),
        ("prefer_remote = true", BuildMode::PreferRemote),
        (
            "prefer_remote = true\nbuild_mode = 'automatic'",
            BuildMode::Automatic,
        ),
        (
            "prefer_remote = true\nbuild_mode = 'prefer_local'",
            BuildMode::PreferLocal,
        ),
        ("build_mode = 'prefer_remote'", BuildMode::PreferRemote),
    ] {
        assert_eq!(
            toml::from_str::<Config>(text).unwrap().build_mode(),
            expected
        );
    }
    assert!(toml::from_str::<Config>("build_mode = 'unknown'").is_err());
}

#[test]
fn the_compile_cache_is_on_by_default_with_ten_gb() {
    let c = Config::default();
    assert!(c.cache);
    assert_eq!(c.cache_entries_max_gb, 10);
    let off: Config = toml::from_str(
        "cache = false
cache_entries_max_gb = 2",
    )
    .unwrap();
    assert!(!off.cache);
    assert_eq!(off.cache_entries_max_gb, 2);
}

/// CF-25: build-script variables are accepted unless the operator opts out.
#[test]
fn accept_build_env_defaults_to_true_and_can_be_turned_off() {
    assert!(Config::default().accept_build_env);
    let on: Config = toml::from_str("node_name = \"n\"").unwrap();
    assert!(on.accept_build_env);
    let off: Config = toml::from_str("accept_build_env = false").unwrap();
    assert!(!off.accept_build_env);
}
