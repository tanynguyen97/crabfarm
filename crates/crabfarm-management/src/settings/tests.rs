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

#[test]
fn capacity_preserves_comments_and_unknown_fields_and_rejects_zero_local_slots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "slots = 4 # worker\nlocal_slots = 6 # local\nfuture_setting = 'keep'\n",
    )
    .unwrap();
    set_capacity(dir.path(), 0, 2, false).unwrap();
    let cfg = Config::load(dir.path()).unwrap();
    assert_eq!(
        (cfg.slots, cfg.local_slots, cfg.accept_remote_jobs),
        (0, 2, false)
    );
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("# worker"));
    assert!(saved.contains("# local"));
    assert!(saved.contains("future_setting = 'keep'"));
    assert!(set_capacity(dir.path(), 4, 0, true).is_err());
    assert!(set_capacity(dir.path(), 129, 1, true).is_err());
    assert!(set_capacity(dir.path(), 1, 129, true).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), saved);
    assert_eq!(apply(dir.path()).unwrap(), ApplyOutcome::SavedForNextStart);
}

#[test]
fn cache_policy_round_trips_preserves_capacity_and_refuses_invalid_updates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "slots = 4\ncache = false # reuse\ncache_max_gb = 20 # inputs\nfuture_setting = 'keep'\n",
    )
    .unwrap();
    let settings = CacheSettings {
        cache: true,
        retain_blobs: false,
        cache_worktrees: false,
        cache_entries_max_gb: 5,
        cache_max_gb: 0,
        cache_max_age_days: 4,
    };
    set_cache(dir.path(), settings).unwrap();
    let config = Config::load(dir.path()).unwrap();
    assert_eq!(CacheSettings::from(&config), settings);
    assert_eq!(config.slots, 4);
    let saved = std::fs::read_to_string(&path).unwrap();
    for preserved in ["# reuse", "# inputs", "future_setting = 'keep'"] {
        assert!(saved.contains(preserved));
    }
    assert!(
        set_cache(
            dir.path(),
            CacheSettings {
                cache_max_gb: u64::MAX,
                ..settings
            }
        )
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    std::fs::write(&path, "cache = 'invalid'\n").unwrap();
    assert!(set_cache(dir.path(), settings).is_err());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "cache = 'invalid'\n"
    );
}

#[test]
fn cache_apply_requires_active_values_even_when_reload_is_acknowledged() {
    use crate::proto::{Message, NodeId, Status};
    for reports_cache_settings in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let _lock = crate::node::NodeLock::acquire(dir.path()).unwrap();
        let expected = CacheSettings {
            cache: true,
            retain_blobs: true,
            cache_worktrees: true,
            cache_entries_max_gb: 7,
            cache_max_gb: 9,
            cache_max_age_days: 3,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (listener, token) = runtime.block_on(crate::ipc::bind(dir.path())).unwrap();
        let server = std::thread::spawn(move || {
            runtime.block_on(async move {
                for request in [Message::ReloadSettings, Message::QueryStatus] {
                    let (tcp, _) =
                        tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept())
                            .await
                            .unwrap()
                            .unwrap();
                    let mut conn = crate::transport::FramedConn::new(tcp);
                    assert_eq!(
                        crate::ipc::authenticate(&mut conn, &token).await,
                        crate::ipc::Auth::Accepted
                    );
                    assert_eq!(conn.recv().await.unwrap(), Some(request.clone()));
                    let reply = if request == Message::ReloadSettings {
                        Message::SettingsReloaded
                    } else {
                        Message::FarmStatus {
                            local: Status {
                                node_id: NodeId([1; 16]),
                                node_name: "fixture".into(),
                                host_triple: "host".into(),
                                slots_total: 2,
                                slots_busy: 0,
                                queue_len: 0,
                                speed: 100,
                                toolchains: vec![],
                                targets: vec![],
                                accepting: true,
                            },
                            peers: vec![],
                            counters: if reports_cache_settings {
                                vec![
                                    ("cache_configured".into(), 1),
                                    ("retain_blobs".into(), 1),
                                    ("cache_worktrees".into(), 1),
                                    ("cache_entries_max_gb".into(), 7),
                                    ("cache_max_gb".into(), 9),
                                    ("cache_max_age_days".into(), 3),
                                ]
                            } else {
                                vec![("cache_enabled".into(), 1)]
                            },
                        }
                    };
                    conn.send(&reply).await.unwrap();
                }
            })
        });
        let applied = update_cache(dir.path(), expected).unwrap();
        assert_eq!(
            matches!(applied, SettingsTransactionOutcome::Applied),
            reports_cache_settings
        );
        assert_eq!(
            matches!(applied, SettingsTransactionOutcome::SavedButUnconfirmed(_)),
            !reports_cache_settings
        );
        assert_eq!(
            CacheSettings::from(&Config::load(dir.path()).unwrap()),
            expected
        );
        server.join().unwrap();
    }
}

#[test]
fn proc_macro_apply_requires_matching_active_policy_even_when_reload_is_acknowledged() {
    use crate::proto::{Message, NodeId, Status};
    for reported in [None, Some(0), Some(1)] {
        let dir = tempfile::tempdir().unwrap();
        let _lock = crate::node::NodeLock::acquire(dir.path()).unwrap();
        let expected = crate::config::ProcMacroPolicy::Strict;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (listener, token) = runtime.block_on(crate::ipc::bind(dir.path())).unwrap();
        let server = std::thread::spawn(move || {
            runtime.block_on(async move {
                for request in [Message::ReloadSettings, Message::QueryStatus] {
                    let (tcp, _) =
                        tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept())
                            .await
                            .unwrap()
                            .unwrap();
                    let mut conn = crate::transport::FramedConn::new(tcp);
                    assert_eq!(
                        crate::ipc::authenticate(&mut conn, &token).await,
                        crate::ipc::Auth::Accepted
                    );
                    assert_eq!(conn.recv().await.unwrap(), Some(request.clone()));
                    let reply = if request == Message::ReloadSettings {
                        Message::SettingsReloaded
                    } else {
                        Message::FarmStatus {
                            local: Status {
                                node_id: NodeId([1; 16]),
                                node_name: "fixture".into(),
                                host_triple: "host".into(),
                                slots_total: 2,
                                slots_busy: 0,
                                queue_len: 0,
                                speed: 100,
                                toolchains: vec![],
                                targets: vec![],
                                accepting: true,
                            },
                            peers: vec![],
                            counters: reported
                                .map(|value| vec![("proc_macro_strict".into(), value)])
                                .unwrap_or_default(),
                        }
                    };
                    conn.send(&reply).await.unwrap();
                }
            })
        });
        let applied = update_proc_macro_policy(dir.path(), expected).unwrap();
        assert_eq!(
            matches!(applied, SettingsTransactionOutcome::Applied),
            reported == Some(1)
        );
        assert_eq!(
            matches!(applied, SettingsTransactionOutcome::SavedButUnconfirmed(_)),
            reported != Some(1)
        );
        server.join().unwrap();
    }
}

#[test]
fn coordinator_apply_requires_matching_reported_values() {
    use crate::proto::{Message, NodeId, Status};
    for hosting in [None, Some(0), Some(1)] {
        let dir = tempfile::tempdir().unwrap();
        let _lock = crate::node::NodeLock::acquire(dir.path()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (listener, token) = runtime.block_on(crate::ipc::bind(dir.path())).unwrap();
        let server = std::thread::spawn(move || {
            runtime.block_on(async move {
                for request in [Message::ReloadSettings, Message::QueryStatus] {
                    let (tcp, _) =
                        tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept())
                            .await
                            .unwrap()
                            .unwrap();
                    let mut conn = crate::transport::FramedConn::new(tcp);
                    assert_eq!(
                        crate::ipc::authenticate(&mut conn, &token).await,
                        crate::ipc::Auth::Accepted
                    );
                    assert_eq!(conn.recv().await.unwrap().as_ref(), Some(&request));
                    let reply = if request == Message::ReloadSettings {
                        Message::SettingsReloaded
                    } else {
                        Message::FarmStatus {
                            local: Status {
                                node_id: NodeId([1; 16]),
                                node_name: "fixture".into(),
                                host_triple: "host".into(),
                                slots_total: 2,
                                slots_busy: 0,
                                queue_len: 0,
                                speed: 100,
                                toolchains: vec![],
                                targets: vec![],
                                accepting: true,
                            },
                            peers: vec![],
                            counters: hosting
                                .into_iter()
                                .map(|value| ("remote_build".into(), value))
                                .collect(),
                        }
                    };
                    conn.send(&reply).await.unwrap();
                }
            })
        });
        let outcome = update_remote_build(dir.path(), true).unwrap();
        server.join().unwrap();
        assert!(Config::load(dir.path()).unwrap().remote_build);
        assert!(
            match hosting {
                Some(1) => matches!(outcome, SettingsTransactionOutcome::Applied),
                _ => matches!(outcome, SettingsTransactionOutcome::SavedButUnconfirmed(_)),
            },
            "unexpected outcome for hosting={hosting:?}: {outcome:?}"
        );
    }
}

#[test]
fn proc_macro_policy_save_preserves_comments_and_is_usable_offline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "# retained\nslots = 3 # capacity\nproc_macro_policy = 'sandbox' # policy\n",
    )
    .unwrap();
    set_proc_macro_policy(dir.path(), crate::config::ProcMacroPolicy::Strict).unwrap();
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(saved.contains("# retained"));
    assert!(saved.contains("slots = 3 # capacity"));
    assert!(saved.contains("# policy"));
    assert_eq!(
        crate::config::Config::load(dir.path())
            .unwrap()
            .proc_macro_policy,
        crate::config::ProcMacroPolicy::Strict
    );
    assert_eq!(
        apply_proc_macro_policy(dir.path(), crate::config::ProcMacroPolicy::Strict).unwrap(),
        ApplyOutcome::SavedForNextStart
    );
}
#[test]
fn administrative_operations_serialize_through_confirmation() {
    use std::sync::mpsc;
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let first = std::thread::spawn(move || {
        administrative_operation(&path, || {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        })
        .unwrap();
    });
    entered_rx.recv().unwrap();
    let path = dir.path().to_owned();
    let (second_tx, second_rx) = mpsc::channel();
    let second = std::thread::spawn(move || {
        administrative_operation(&path, || second_tx.send(()).unwrap()).unwrap();
    });
    let early = second_rx.recv_timeout(Duration::from_millis(300));
    release_tx.send(()).unwrap();
    first.join().unwrap();
    second.join().unwrap();
    assert!(
        early.is_err(),
        "second operation entered before confirmation completed"
    );
}

#[test]
fn administrative_operation_child() {
    let Some(dir) = std::env::var_os("CRABFARM_TEST_OPERATION_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::write(dir.join("child-ready"), "ready").unwrap();
    administrative_operation(&dir, || {
        std::fs::write(dir.join("child-entered"), "entered")
    })
    .unwrap()
    .unwrap();
}

#[test]
fn administrative_lock_blocks_another_process_but_not_manual_edits() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    administrative_operation(path, || {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "settings::tests::administrative_operation_child"])
            .env("CRABFARM_TEST_OPERATION_DIR", path)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !path.join("child-ready").exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(path.join("child-ready").exists(), "child did not start");
        std::fs::write(path.join("config.toml"), "prefer_remote = true\n").unwrap();
        assert!(Config::load(path).unwrap().prefer_remote);
        assert!(!path.join("child-entered").exists());
        child
    })
    .unwrap()
    .wait()
    .unwrap();
    assert!(path.join("child-entered").exists());
}

#[test]
fn settings_transaction_distinguishes_saved_but_unconfirmed_from_not_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "proc_macro_policy = 'sandbox'\n").unwrap();

    let saved =
        update_proc_macro_policy(dir.path(), crate::config::ProcMacroPolicy::Strict).unwrap();
    assert!(matches!(
        saved,
        SettingsTransactionOutcome::SavedForNextStart
    ));
    assert_eq!(
        crate::config::Config::load(dir.path())
            .unwrap()
            .proc_macro_policy,
        crate::config::ProcMacroPolicy::Strict
    );

    std::fs::write(&path, "proc_macro_policy = 'invalid'\n").unwrap();
    let not_saved = update_proc_macro_policy(dir.path(), crate::config::ProcMacroPolicy::Strict);
    assert!(not_saved.is_err());
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "proc_macro_policy = 'invalid'\n"
    );
}

#[test]
fn transaction_keeps_apply_failure_as_a_saved_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let result = transaction(
        dir.path(),
        || set_capacity(dir.path(), 3, 2, false),
        || anyhow::bail!("reload fixture"),
    )
    .unwrap();
    let SettingsTransactionOutcome::SavedButUnconfirmed(error) = result else {
        panic!("reload failure lost its saved state");
    };
    assert_eq!(error.to_string(), "reload fixture");
    assert_eq!(Config::load(dir.path()).unwrap().local_slots, 2);

    let result = transaction(
        dir.path(),
        || anyhow::bail!("save fixture"),
        || panic!("must not reload after a failed save"),
    );
    assert_eq!(result.unwrap_err().to_string(), "save fixture");
}

#[test]
fn transaction_holds_administrative_lock_during_save_and_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let assert_locked = || {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.path().join("settings-operation.lock"))
            .unwrap();
        assert!(
            file.try_lock().is_err(),
            "transaction released its lock early"
        );
    };
    let outcome = transaction(
        dir.path(),
        || {
            assert_locked();
            set_capacity(dir.path(), 3, 2, false)
        },
        || {
            assert_locked();
            Ok(ApplyOutcome::Applied)
        },
    )
    .unwrap();
    assert!(matches!(outcome, SettingsTransactionOutcome::Applied));
}

#[test]
fn all_transaction_entrypoints_save_for_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let mode = crate::config::BuildMode::Adaptive;
    assert!(matches!(
        update_build_mode(dir.path(), mode).unwrap(),
        SettingsTransactionOutcome::SavedForNextStart
    ));
    assert_eq!(Config::load(dir.path()).unwrap().build_mode(), mode);
    assert!(matches!(
        update_capacity(dir.path(), 3, 2, false).unwrap(),
        SettingsTransactionOutcome::SavedForNextStart
    ));
    let config = Config::load(dir.path()).unwrap();
    assert_eq!(
        (config.slots, config.local_slots, config.accept_remote_jobs),
        (3, 2, false)
    );
    let settings = CacheSettings {
        cache: false,
        ..CacheSettings::from(&config)
    };
    assert!(matches!(
        update_cache(dir.path(), settings).unwrap(),
        SettingsTransactionOutcome::SavedForNextStart
    ));
    assert_eq!(
        CacheSettings::from(&Config::load(dir.path()).unwrap()),
        settings
    );
}

#[test]
fn remote_build_settings_round_trip_without_touching_other_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "# coordinator\nremote_build = false # opt in\nremote_build_workers = true\n[future]\nkey = 42\n",
    )
    .unwrap();
    for on in [true, false] {
        assert!(matches!(
            update_remote_build(dir.path(), on).unwrap(),
            SettingsTransactionOutcome::SavedForNextStart
        ));
        let saved = Config::load(dir.path()).unwrap();
        assert_eq!(saved.remote_build, on);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("remote_build_workers = true"));
        assert!(text.contains(&format!("# coordinator\nremote_build = {on} # opt in")));
        assert!(text.contains("[future]\nkey = 42"));
    }
    let invalid = "remote_build = 'not a boolean'\n";
    std::fs::write(&path, invalid).unwrap();
    assert!(update_remote_build(dir.path(), false).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), invalid);
}
