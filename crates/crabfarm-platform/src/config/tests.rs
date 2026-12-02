use super::*;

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
