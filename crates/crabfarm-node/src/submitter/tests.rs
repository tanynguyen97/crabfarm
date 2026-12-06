use super::*;
use crate::proto::PathStyle;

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
        base: Instant::now() - Duration::from_secs(40),
        last_ms: AtomicU64::new(9_000),
        remote: AtomicBool::new(true),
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
