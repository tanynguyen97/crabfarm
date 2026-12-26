use super::*;

#[test]
fn legacy_retired_settings_are_inert_on_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let text = "remote_build = true\nremote_linking = true\nremote_build_retain = true\nremote_build_registry = true\nremote_build_workers = true\nslots = 3\n[[remote_workspaces]]\nroot = 'checkout'\nfiles = ['Cargo.toml']\n";
    std::fs::write(&path, text).unwrap();
    let (config, retired) = Config::load_with_retired_settings(dir.path()).unwrap();
    assert_eq!(
        retired,
        [
            "remote_build",
            "remote_linking",
            "remote_build_retain",
            "remote_build_registry",
            "remote_build_workers",
            "remote_workspaces",
        ]
    );
    assert_eq!(config.slots, 3);
    assert!(!config.remote_build);
    assert!(!config.remote_linking);
    assert!(config.remote_workspaces.is_empty());
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    assert!(!dir.path().join("settings.lock").exists());
}

#[test]
fn default_data_directory_uses_the_fork_namespace() {
    let dirs = default_project_dirs().unwrap();
    #[cfg(windows)]
    assert!(dirs.data_dir().ends_with(r"tanynguyen97\crabfarm\data"));
    #[cfg(target_os = "macos")]
    assert!(dirs.data_dir().ends_with("dev.tanynguyen97.crabfarm"));
    #[cfg(not(any(windows, target_os = "macos")))]
    assert!(dirs.data_dir().ends_with("crabfarm"));
}

#[test]
fn adaptive_mode_is_opt_in() {
    let cfg: Config = toml::from_str("build_mode = 'adaptive'").unwrap();
    assert_eq!(cfg.build_mode(), BuildMode::Adaptive);
    assert_eq!(cfg.adaptive_memory_reserve_mb, 1024);
    assert_eq!(cfg.adaptive_job_memory_mb, 1024);
    assert_eq!(Config::default().build_mode(), BuildMode::Automatic);
}

#[test]
fn capacity_defaults_to_half_logical_cpus_with_one_minimum() {
    let logical_cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
    let expected = (logical_cpus / 2)
        .max(1)
        .min(crate::proto::MAX_JOBS as usize) as u32;
    let config = Config::default();
    assert_eq!(config.slots, expected);
    assert_eq!(config.local_slots, expected);
}

#[test]
fn adaptive_limits_reject_zero_budgets_and_invalid_cpu_thresholds() {
    for text in [
        "adaptive_cpu_percent = 0",
        "adaptive_cpu_percent = 101",
        "adaptive_job_memory_mb = 0",
    ] {
        let cfg: Config = toml::from_str(text).unwrap();
        assert!(cfg.validate().is_err());
    }
    assert!(Config::default().validate().is_ok());
}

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
    assert_eq!(c.cache_max_age_days, 3);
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

#[test]
fn worktree_sharing_defaults_on_and_preserves_explicit_disable() {
    assert!(Config::default().cache_worktrees);
    assert!(
        toml::from_str::<Config>("slots = 4")
            .unwrap()
            .cache_worktrees
    );
    assert!(
        !toml::from_str::<Config>("cache_worktrees = false")
            .unwrap()
            .cache_worktrees
    );
}

#[test]
fn config_loader_enforces_the_same_capacity_and_cache_bounds_as_editors() {
    for text in [
        "slots = 129",
        "local_slots = 0",
        "local_slots = 129",
        "cache_max_gb = 17179869184",
    ] {
        let config: Config = toml::from_str(text).unwrap();
        assert!(config.validate().is_err(), "{text}");
    }
}

#[test]
fn proc_macro_policy_rejects_unknown_modes() {
    assert!(toml::from_str::<Config>("proc_macro_policy = 'unknown'").is_err());
    assert_eq!(
        Config::default().proc_macro_policy,
        ProcMacroPolicy::Sandbox
    );
    assert_eq!(
        toml::from_str::<Config>("proc_macro_policy = 'strict'")
            .unwrap()
            .proc_macro_policy,
        ProcMacroPolicy::Strict
    );
}

#[test]
fn extra_input_declarations_are_bounded_and_absolute() {
    let root = if cfg!(windows) { "C:/work" } else { "/work" };
    let declaration = |package: &str, files: &str| {
        format!("[[extra_inputs]]\npackage = '{package}'\nfiles = [{files}]")
    };
    let package = format!("{root}/pkg");
    let file = format!("'{root}/generated.txt'");
    let valid = declaration(&package, &file);
    let config: Config = toml::from_str(&valid).unwrap();
    config.validate().unwrap();
    for invalid in [
        declaration("relative", &file),
        declaration(&package, "'relative'"),
        declaration(&package, ""),
        format!("{valid}\n{valid}"),
    ] {
        assert!(
            toml::from_str::<Config>(&invalid)
                .unwrap()
                .validate()
                .is_err()
        );
    }
}
#[test]
fn build_mode_editor_values_match_serialization_and_legacy_behavior() {
    for (mode, spelling, legacy) in [
        (BuildMode::Automatic, "automatic", false),
        (BuildMode::PreferRemote, "prefer_remote", true),
        (BuildMode::PreferLocal, "prefer_local", false),
        (BuildMode::Adaptive, "adaptive", false),
    ] {
        let (actual, actual_legacy) = build_mode_config_values(mode);
        assert_eq!((actual.as_str(), actual_legacy), (spelling, legacy));
        let config: Config = toml::from_str(&format!(
            "build_mode = '{actual}'\nprefer_remote = {actual_legacy}"
        ))
        .unwrap();
        assert_eq!(config.build_mode(), mode);
        assert_eq!(config.prefer_remote, legacy);
    }
}
