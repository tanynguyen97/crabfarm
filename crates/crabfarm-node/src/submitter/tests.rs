use super::*;
use crate::proto::PathStyle;

fn running_history_test_node(slots: u32) -> (tempfile::TempDir, Arc<Node>) {
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "running", "peer");
    let node = crate::node::tests::make_test_node(dir.path(), id, slots);
    (dir, node)
}

#[tokio::test]
async fn tracked_local_library_disconnect_discards_record_and_counts_loss() {
    use crate::transport::FramedConn;

    let (dir, node) = running_history_test_node(1);
    let output = ClientPath::from_local(&dir.path().join("libexample.rmeta"), dir.path()).unwrap();
    let (client, server) = tokio::io::duplex(4096);
    let handler = tokio::spawn(node.clone().handle_ipc(Link::new(FramedConn::new(server))));
    let mut client = FramedConn::new(client);
    client
        .send(&Message::TrackLocalLibrary {
            job_id: crate::proto::JobId([1; 16]),
            crate_name: "example".into(),
            produces: vec![output.clone()],
            externs: Vec::new(),
            repo_name: None,
        })
        .await
        .unwrap();
    let exchange = async {
        assert!(matches!(
            client.recv().await.unwrap(),
            Some(Message::RunLocal { .. })
        ));
        std::fs::write(output.to_local(), b"metadata").unwrap();
        client
            .send(&Message::LocalArtifact {
                path: output.clone(),
            })
            .await
            .unwrap();
        assert!(matches!(
            client.recv().await.unwrap(),
            Some(Message::LocalArtifactChecked)
        ));
        assert_eq!(lock(&node.depgraph).state_of(&output), Some(true));
        drop(client);
        handler.await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(5), exchange)
        .await
        .unwrap();
    assert_eq!(lock(&node.depgraph).state_of(&output), None);
    assert!(
        node.counters_snapshot()
            .contains(&("local_library.tracking_disconnected".into(), 1))
    );
}

#[tokio::test]
async fn tracked_local_library_completes_native_and_proc_macro_plans() {
    use crate::transport::FramedConn;

    let proc_macro = if cfg!(windows) {
        "derive_mac.dll"
    } else if cfg!(target_os = "macos") {
        "libderive_mac.dylib"
    } else {
        "libderive_mac.so"
    };
    for (case, produces, externs) in [
        (
            "native",
            vec!["libexample.rmeta", "libexample.rlib"],
            vec!["libdep.rmeta"],
        ),
        ("proc_macro", vec![proc_macro], vec![]),
    ] {
        let (dir, node) = running_history_test_node(1);
        let produces: Vec<_> = produces
            .iter()
            .map(|name| ClientPath::from_local(&dir.path().join(name), dir.path()).unwrap())
            .collect();
        let externs: Vec<_> = externs
            .iter()
            .map(|name| ClientPath::from_local(&dir.path().join(name), dir.path()).unwrap())
            .collect();
        for path in produces.iter().chain(&externs) {
            std::fs::write(path.to_local(), b"before").unwrap();
        }
        let (client, server) = tokio::io::duplex(4096);
        let handler = tokio::spawn(node.clone().handle_ipc(Link::new(FramedConn::new(server))));
        let mut client = FramedConn::new(client);
        client
            .send(&Message::TrackLocalLibrary {
                job_id: crate::proto::JobId([case.as_bytes()[0]; 16]),
                crate_name: case.into(),
                produces: produces.clone(),
                externs,
                repo_name: None,
            })
            .await
            .unwrap();
        let exchange = async {
            assert!(matches!(
                client.recv().await.unwrap(),
                Some(Message::RunLocal { .. })
            ));
            for path in &produces {
                std::fs::write(path.to_local(), b"fresh artifact").unwrap();
                client
                    .send(&Message::LocalArtifact { path: path.clone() })
                    .await
                    .unwrap();
                assert!(matches!(
                    client.recv().await.unwrap(),
                    Some(Message::LocalArtifactChecked)
                ));
                assert_eq!(lock(&node.depgraph).state_of(path), Some(true));
            }
            client
                .send(&Message::LocalDone {
                    code: 0,
                    produces: Vec::new(),
                    capture: None,
                })
                .await
                .unwrap();
            handler.await.unwrap();
        };
        tokio::time::timeout(Duration::from_secs(5), exchange)
            .await
            .unwrap();
        for path in &produces {
            assert_eq!(
                lock(&node.depgraph).state_of(path),
                Some(true),
                "{case}: {}",
                path.path
            );
        }
    }
}

fn assert_running_history(node: &Node, expected: &[(u64, u64, u64)]) {
    let Message::FarmStatus { counters, .. } = node.farm_status() else {
        panic!("expected FarmStatus");
    };
    let actual: std::collections::BTreeMap<_, _> = counters
        .into_iter()
        .filter(|(key, _)| key.starts_with("running_history."))
        .collect();
    let mut fields = std::collections::BTreeMap::from([(
        "running_history.count".to_owned(),
        expected.len() as u64,
    )]);
    for (age, &(local, remote, serving)) in expected.iter().enumerate() {
        for (series, peak) in [("local", local), ("remote", remote), ("serving", serving)] {
            fields.insert(format!("running_history.{age}.{series}"), peak);
        }
    }
    assert_eq!(actual.len(), fields.len(), "number of history counters");
    for (field, value) in fields {
        assert_eq!(actual.get(&field), Some(&value), "history counter {field}");
    }
}

#[tokio::test(start_paused = true)]
async fn running_history_keeps_short_jobs_until_rollover() {
    let (_dir, node) = running_history_test_node(1);
    tokio::time::advance(Duration::from_millis(250)).await;
    let local = RunningGuard::new(&node, false);
    tokio::time::advance(Duration::from_millis(500)).await;
    drop(local);
    let local = RunningGuard::new(&node, false);
    tokio::time::advance(Duration::from_millis(500)).await;
    drop(local);

    assert_eq!(node.running_local.load(Ordering::Relaxed), 0);
    assert_running_history(&node, &[(1, 0, 0)]);
    tokio::time::advance(Duration::from_millis(1750)).await;
    assert_running_history(&node, &[(0, 0, 0), (1, 0, 0)]);
}

#[tokio::test(start_paused = true)]
async fn running_history_carries_live_counts_across_unsampled_buckets() {
    let (_dir, node) = running_history_test_node(2);
    let local = RunningGuard::new(&node, false);
    let remote = RunningGuard::new(&node, true);
    let serving = node.reserve_slot().unwrap();
    tokio::time::advance(Duration::from_secs(1)).await;
    let second_local = RunningGuard::new(&node, false);
    let second_serving = node.reserve_slot().unwrap();
    assert!(node.reserve_slot().is_none());
    tokio::time::advance(Duration::from_secs(1)).await;
    drop(second_local);
    let second_remote = RunningGuard::new(&node, true);
    tokio::time::advance(Duration::from_millis(500)).await;
    drop(second_remote);

    tokio::time::advance(Duration::from_millis(4500)).await;
    drop((remote, second_serving));
    assert_running_history(&node, &[(1, 1, 2), (1, 1, 2), (2, 2, 2)]);
    drop((local, serving));
    tokio::time::advance(Duration::from_secs(3)).await;
    assert_running_history(&node, &[(0, 0, 0), (1, 1, 2), (1, 1, 2), (2, 2, 2)]);
}

#[tokio::test(start_paused = true)]
async fn running_history_fills_idle_buckets_and_evicts_old_peaks() {
    let (_dir, node) = running_history_test_node(1);
    assert_running_history(&node, &[(0, 0, 0)]);
    let serving = node.reserve_slot().unwrap();
    tokio::time::advance(Duration::from_secs(1)).await;
    drop(serving);
    tokio::time::advance(Duration::from_secs(176)).await;
    let mut expected = [(0, 0, 0); 60];
    expected[59] = (0, 0, 1);
    assert_running_history(&node, &expected);

    tokio::time::advance(Duration::from_secs(3)).await;
    assert_running_history(&node, &[(0, 0, 0); 60]);
    let remote = RunningGuard::new(&node, true);
    tokio::time::advance(Duration::from_secs(24 * 60 * 60 + 1)).await;
    drop(remote);
    assert_running_history(&node, &[(0, 1, 0); 60]);
    tokio::time::advance(Duration::from_secs(24 * 60 * 60)).await;
    assert_running_history(&node, &[(0, 0, 0); 60]);
}

#[tokio::test(start_paused = true)]
async fn running_history_records_concurrent_guard_transitions() {
    const WORKERS: usize = 8;
    let (_dir, node) = running_history_test_node(WORKERS as u32);
    let ready = std::sync::Barrier::new(WORKERS);
    let runtime = tokio::runtime::Handle::current();
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                let _runtime = runtime.enter();
                let _local = RunningGuard::new(&node, false);
                let _remote = RunningGuard::new(&node, true);
                let serving = node.reserve_slot();
                ready.wait();
                assert!(serving.is_some());
            });
        }
    });

    assert_eq!(node.running_local.load(Ordering::Relaxed), 0);
    assert_eq!(node.running_remote.load(Ordering::Relaxed), 0);
    assert_eq!(node.own_status().slots_busy, 0);
    let peak = WORKERS as u64;
    assert_running_history(&node, &[(peak, peak, peak)]);
}

#[tokio::test]
async fn adaptive_queue_waits_for_memory_and_drops_disconnected_waiters() {
    use crate::transport::FramedConn;
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "queue", "peer");
    let mut node = crate::node::tests::make_test_node(dir.path(), id, 1);
    Arc::get_mut(&mut node)
        .unwrap()
        .live_settings
        .get_mut()
        .unwrap()
        .build_mode = crate::config::BuildMode::Adaptive;
    *lock(&node.resources.sample) = Some(crate::resources::Sample {
        cpu_percent: 0.0,
        total_bytes: 16 << 30,
        available_bytes: 1 << 30,
        at: Instant::now(),
    });
    let (client, server) = tokio::io::duplex(4096);
    let task_node = node.clone();
    let handler = tokio::spawn(async move {
        task_node
            .handle_ipc(Link::new(FramedConn::new(server)))
            .await
    });
    let mut client = FramedConn::new(client);
    client
        .send(&Message::QueueLocal {
            job_id: crate::proto::JobId([9; 16]),
            crate_name: "link_job".into(),
            reason: LocalReason::Linking,
            repo_name: None,
        })
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), client.recv())
            .await
            .is_err()
    );
    assert_eq!(node.own_status().queue_len, 1);
    assert_eq!(node.running_local.load(Ordering::Relaxed), 0);
    assert_eq!(
        lock(&node.activity).snapshot()[0].local_reason,
        Some(LocalReason::Linking)
    );
    drop(client);
    tokio::time::timeout(Duration::from_secs(2), handler)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(node.own_status().queue_len, 0);
    assert_eq!(node.local_sem.available_permits(), 1);
}

#[tokio::test]
async fn adaptive_local_only_admission_releases_slot_after_local_done() {
    use crate::transport::FramedConn;
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "queue", "peer");
    let mut node = crate::node::tests::make_test_node(dir.path(), id, 1);
    Arc::get_mut(&mut node)
        .unwrap()
        .live_settings
        .get_mut()
        .unwrap()
        .build_mode = crate::config::BuildMode::Adaptive;
    *lock(&node.resources.sample) = Some(crate::resources::Sample {
        cpu_percent: 0.0,
        total_bytes: 16 << 30,
        available_bytes: 8 << 30,
        at: Instant::now(),
    });
    let (client, server) = tokio::io::duplex(4096);
    let task_node = node.clone();
    let handler = tokio::spawn(async move {
        task_node
            .handle_ipc(Link::new(FramedConn::new(server)))
            .await
    });
    let mut client = FramedConn::new(client);
    client
        .send(&Message::QueueLocal {
            job_id: crate::proto::JobId([8; 16]),
            crate_name: "clippy_job".into(),
            reason: LocalReason::NonRustcDriver,
            repo_name: None,
        })
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(2), client.recv())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        reply,
        Message::RunLocal {
            reason: LocalReason::NonRustcDriver
        }
    ));
    assert_eq!(node.running_local.load(Ordering::Relaxed), 1);
    assert_eq!(
        lock(&node.activity).snapshot()[0].local_reason,
        Some(LocalReason::NonRustcDriver)
    );
    assert!(
        node.counters_snapshot()
            .contains(&("local.NonRustcDriver".into(), 1))
    );
    client
        .send(&Message::LocalDone {
            code: 0,
            produces: Vec::new(),
            capture: None,
        })
        .await
        .unwrap();
    drop(client);
    tokio::time::timeout(Duration::from_secs(2), handler)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(node.running_local.load(Ordering::Relaxed), 0);
    assert_eq!(node.local_sem.available_permits(), 1);
    let jobs = lock(&node.activity).snapshot();
    assert_eq!(jobs[0].local_reason, Some(LocalReason::NonRustcDriver));
    assert_eq!(jobs[0].state, crate::proto::JobState::Succeeded);
}

fn win(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Windows, s).unwrap()
}

#[tokio::test]
async fn adaptive_wait_observes_shutdown_without_leaking_queue_or_permit() {
    use crate::transport::FramedConn;
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "shutdown_queue", "peer");
    let mut node = crate::node::tests::make_test_node(dir.path(), id, 1);
    Arc::get_mut(&mut node)
        .unwrap()
        .live_settings
        .get_mut()
        .unwrap()
        .build_mode = crate::config::BuildMode::Adaptive;
    *lock(&node.resources.sample) = Some(crate::resources::Sample {
        cpu_percent: 99.0,
        total_bytes: 16 << 30,
        available_bytes: 8 << 30,
        at: Instant::now(),
    });
    let (client, server) = tokio::io::duplex(4096);
    let task_node = node.clone();
    let handler = tokio::spawn(async move {
        task_node
            .handle_ipc(Link::new(FramedConn::new(server)))
            .await
    });
    let mut client = FramedConn::new(client);
    client
        .send(&Message::QueueLocal {
            job_id: crate::proto::JobId([7; 16]),
            crate_name: "waiting_job".into(),
            reason: LocalReason::Incremental,
            repo_name: None,
        })
        .await
        .unwrap();
    // Wait until the request is queued without relying on scheduler timing.
    tokio::time::timeout(Duration::from_secs(2), async {
        while node.own_status().queue_len == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    node.shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(2), handler)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(node.own_status().queue_len, 0);
    assert_eq!(node.local_sem.available_permits(), 1);
}

#[test]
fn prefix_matching_is_component_wise() {
    let prefixes = vec![r"C:\secret".to_string(), "not a path".to_string()];
    assert!(under_prefix(&prefixes, &win(r"C:\secret\proj\src\lib.rs")));
    assert!(!under_prefix(&prefixes, &win(r"C:\secrets\proj")));
    assert!(!under_prefix(&prefixes, &win(r"C:\other")));
}

/// CF-25: the wrapper hears keepalives while the node waits for a peer slot
/// or a local one, and while a peer is demonstrably alive; not once a peer
/// went quiet, and not after the wrapper was told to run rustc itself.
#[test]
fn keepalive_to_the_wrapper_needs_a_live_job() {
    let live = Liveness::new();
    assert!(
        live.keepalive_due(),
        "no remote attempt: the node is just busy"
    );
    live.set_remote(true);
    assert!(live.keepalive_due(), "peer heard from just now");
    // Age the last frame by hand: 31 s ago.
    let aged = Liveness {
        generation: Default::default(),
        job: std::sync::Mutex::new(None),
        package_root: None,
        track_local_artifacts: false,
        base: Instant::now() - Duration::from_secs(40),
        last_ms: AtomicU64::new(9_000),
        remote: AtomicBool::new(true),
        remote_timing: Default::default(),
        retried_result: AtomicBool::new(false),
        stopped: AtomicBool::new(false),
    };
    assert!(!aged.keepalive_due(), "peer silent for 31 s");
    aged.touch();
    assert!(aged.keepalive_due(), "a frame arrived");
    aged.remote.store(false, Ordering::SeqCst);
    aged.stopped.store(true, Ordering::SeqCst);
    assert!(!aged.keepalive_due(), "the wrapper runs rustc itself");
}

#[tokio::test]
async fn live_mode_change_releases_resource_wait_without_holding_a_slot() {
    use crate::transport::FramedConn;
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "queue", "peer");
    let node = crate::node::tests::make_test_node(dir.path(), id, 1);
    std::fs::write(
        dir.path().join("config.toml"),
        "local_slots = 2\nbuild_mode = 'adaptive'\n",
    )
    .unwrap();
    node.reload_settings().unwrap();
    *lock(&node.resources.sample) = Some(crate::resources::Sample {
        cpu_percent: 0.0,
        total_bytes: 16 << 30,
        available_bytes: 1 << 30,
        at: Instant::now(),
    });
    let (client, server) = tokio::io::duplex(4096);
    let task_node = node.clone();
    let handler = tokio::spawn(async move {
        task_node
            .handle_ipc(Link::new(FramedConn::new(server)))
            .await
    });
    let mut client = FramedConn::new(client);
    client
        .send(&Message::QueueLocal {
            job_id: crate::proto::JobId([8; 16]),
            crate_name: "waiting".into(),
            reason: LocalReason::Linking,
            repo_name: None,
        })
        .await
        .unwrap();
    // The status identifies a queued waiter before changing its admission policy.
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if node.own_status().queue_len == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        node.local_sem.available_permits(),
        2,
        "RAM waiters must not reserve old capacity"
    );
    std::fs::write(
        dir.path().join("config.toml"),
        "local_slots = 1\nbuild_mode = 'automatic'\n",
    )
    .unwrap();
    node.reload_settings().unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), client.recv())
            .await
            .unwrap()
            .unwrap(),
        Some(Message::RunLocal {
            reason: LocalReason::Linking
        })
    );
    assert_eq!(node.local_sem.available_permits(), 0);
    client
        .send(&Message::LocalDone {
            code: 0,
            produces: vec![],
            capture: None,
        })
        .await
        .unwrap();
    drop(client);
    tokio::time::timeout(Duration::from_secs(2), handler)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(node.local_sem.available_permits(), 1);
}

#[tokio::test]
async fn compile_timing_local_counts_only_successful_completed_runs() {
    for code in [Some(0), Some(1), None] {
        let dir = tempfile::tempdir().unwrap();
        let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "timing", "peer");
        let node = crate::node::tests::make_test_node(dir.path(), id, 1);
        let (a, b) = tokio::io::duplex(4096);
        let mut wrapper = Link::new(crate::transport::FramedConn::new(a));
        let mut client = crate::transport::FramedConn::new(b);
        let package = dir.path().join("package");
        std::fs::create_dir(&package).unwrap();
        std::fs::write(package.join("lib.rs"), vec![b' '; 96 * 1024]).unwrap();
        std::fs::write(package.join("notes.md"), vec![b' '; 512 * 1024]).unwrap();
        let live = Liveness {
            generation: Default::default(),
            base: Instant::now() - Duration::from_secs(60),
            package_root: Some(package),
            track_local_artifacts: false,
            job: std::sync::Mutex::new(None),
            last_ms: AtomicU64::new(0),
            remote: AtomicBool::new(false),
            remote_timing: Default::default(),
            retried_result: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        };
        let info = SubmitInfo {
            repo_name: None,
            produces: vec![],
            outputs: Vec::new(),
            externs: vec![],
            input: ClientPath::parse(PathStyle::Posix, "/src/lib.rs").unwrap(),
            search_dirs: vec![],
            link_libs: vec![],
        };
        let client_task = tokio::spawn(async move {
            assert!(matches!(
                client.recv().await.unwrap(),
                Some(Message::RunLocal { .. })
            ));
            tokio::time::sleep(Duration::from_millis(30)).await;
            if let Some(code) = code {
                client
                    .send(&Message::LocalDone {
                        code,
                        produces: vec![],
                        capture: None,
                    })
                    .await
                    .unwrap();
            }
        });
        node.local_phase(&mut wrapper, LocalReason::NoPeer, &info, &live, None)
            .await;
        client_task.await.unwrap();
        let counters = node.counters_snapshot();
        let count = |name: &str| {
            counters
                .iter()
                .find(|(key, _)| key == name)
                .map_or(0, |(_, v)| *v)
        };
        assert_eq!(count("compile_local_samples"), u64::from(code == Some(0)));
        assert_eq!(
            count("compile_local_source.medium.samples"),
            u64::from(code == Some(0))
        );
        assert_eq!(
            count("compile_local_source.medium.bytes"),
            if code == Some(0) { 96 * 1024 } else { 0 }
        );
        if code == Some(0) {
            assert!(
                (20..60_000).contains(&count("compile_local_ms")),
                "queue/setup time must be excluded"
            );
        } else {
            assert_eq!(count("compile_local_ms"), 0);
        }
    }
}

#[tokio::test]
async fn ipc_repeated_admin_then_compiler_takes_over_connection() {
    use crate::transport::FramedConn;
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "session", "peer");
    let node = crate::node::tests::make_test_node(dir.path(), id, 1);
    let (client, server) = tokio::io::duplex(65536);
    let handler = tokio::spawn(node.clone().handle_ipc(Link::new(FramedConn::new(server))));
    let mut client = FramedConn::new(client);
    for request in [
        Message::QueryStatus,
        Message::QueryActivity,
        Message::QueryStatus,
    ] {
        let status = matches!(request, Message::QueryStatus);
        client.send(&request).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(3), client.recv())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(if status {
            matches!(reply, Message::FarmStatus { .. })
        } else {
            matches!(reply, Message::RecentActivity { .. })
        });
    }
    client
        .send(&Message::QueueLocal {
            job_id: crate::proto::JobId([42; 16]),
            crate_name: "session_job".into(),
            reason: LocalReason::Linking,
            repo_name: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(3), client.recv())
            .await
            .unwrap()
            .unwrap(),
        Some(Message::RunLocal { .. })
    ));
    client
        .send(&Message::LocalDone {
            code: 0,
            produces: Vec::new(),
            capture: None,
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), handler)
        .await
        .unwrap()
        .unwrap();
    assert!(client.recv().await.unwrap().is_none());
    assert_eq!(node.local_sem.available_permits(), 1);
}

#[tokio::test]
async fn ipc_shutdown_and_unexpected_messages_close_session() {
    use crate::transport::FramedConn;
    for shutdown in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "close", "peer");
        let node = crate::node::tests::make_test_node(dir.path(), id, 1);
        let (client, server) = tokio::io::duplex(4096);
        let handler = tokio::spawn(node.clone().handle_ipc(Link::new(FramedConn::new(server))));
        let mut client = FramedConn::new(client);
        client
            .send(&if shutdown {
                Message::Shutdown
            } else {
                Message::Keepalive
            })
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), handler)
            .await
            .unwrap()
            .unwrap();
        assert!(client.recv().await.unwrap().is_none());
        assert_eq!(node.shutdown.is_cancelled(), shutdown);
    }
}
