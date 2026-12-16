use super::cache::CACHE_PROBES;
use super::*;
use crate::farm;
use crate::proto::{Message, PeerInfo};
use std::path::Path;
use std::time::Instant;

#[test]
fn peer_failure_and_recovery_update_backoff_atomically() {
    let mut peer = PeerState::new_for_test(NodeId([1; 16]), "fixture");
    let now = Instant::now();
    peer.set_reach(Reach::Direct, now);
    assert!(!peer.connect_failed(now));
    assert!(peer.connect_failed(now));
    assert_eq!(peer.reach, Reach::Failing);
    assert!(peer.unreachable_until.is_some());
    peer.set_reach(Reach::Direct, now);
    assert_eq!(peer.reach_failures, 0);
    assert!(peer.unreachable_until.is_none());
    assert!(peer.direct_failed_until.is_none());
}

#[test]
fn inbound_limits_cap_total_and_unauthenticated() {
    let l = InboundLimits::new(5, 2);
    let a = l.admit().unwrap();
    let b = l.admit().unwrap();
    assert!(
        l.admit().is_none(),
        "third unauthenticated connection refused"
    );
    // Authenticating frees the unauthenticated slot but keeps the connection slot.
    let mut a = a;
    a.unauthenticated = None;
    let c = l.admit().unwrap();
    assert!(l.admit().is_none());
    drop((b, c));
    assert!(l.admit().is_some(), "dropped connections free their slots");

    // The total cap: authenticated connections still count.
    let l = InboundLimits::new(3, 8);
    let mut held = Vec::new();
    for _ in 0..3 {
        let mut p = l.admit().unwrap();
        p.unauthenticated = None;
        held.push(p);
    }
    assert!(l.admit().is_none(), "total cap reached");
    held.pop();
    assert!(l.admit().is_some());
}

/// CF-44: `crabfarm cargo` spawns up to `MAX_JOBS` wrappers at once; the
/// IPC unauthenticated-auth cap must not drop a normal build burst.
#[test]
fn ipc_unauthenticated_cap_covers_max_jobs() {
    assert!(
        MAX_IPC_UNAUTHENTICATED >= crate::proto::MAX_JOBS as usize,
        "MAX_IPC_UNAUTHENTICATED ({MAX_IPC_UNAUTHENTICATED}) < MAX_JOBS ({})",
        crate::proto::MAX_JOBS
    );
}

pub(crate) fn make_test_node(dir: &Path, id: Identity, slots: u32) -> Arc<Node> {
    std::fs::create_dir_all(dir.join("cache")).unwrap();
    let cfg = Config {
        slots,
        local_slots: 1,
        cache: false,
        mdns: false,
        prefer_remote: true,
        ..Default::default()
    };
    let tls = TlsContext::new(&id).unwrap();
    let (status_tx, _) = watch::channel(0u64);
    let shutdown = CancellationToken::new();
    Arc::new(Node {
        tasks: crate::tasks::Tasks::new(shutdown.clone()),
        update_idle: Arc::new(super::update_idle::UpdateIdle::new()),
        cleanup: crate::cleanup::Cleanup::new().unwrap(),
        ccache: std::sync::RwLock::new(None),
        cache_ask_sem: Arc::new(Semaphore::new(crate::submitter::CACHE_ASK_CONCURRENCY)),
        cache_serve_sem: Arc::new(Semaphore::new(crate::executor::SERVE_CACHE_LIMIT)),
        cache_fetch_sem: Arc::new(Semaphore::new(crate::submitter::CACHE_FETCH_CONCURRENCY)),
        cache_probe_sem: Arc::new(Semaphore::new(CACHE_PROBES)),
        store: BlobStore::open(&dir.join("cache"), 1 << 24).unwrap(),
        jobserver: NodeJobserver::new(slots.max(1)).unwrap(),
        toolchains: Toolchains::with_installed(dir, false, Vec::new()),
        peers: Default::default(),
        book: Mutex::new(PeerBook::load(dir).unwrap()),
        dialers: Mutex::new(HashSet::new()),
        depgraph: Arc::new(Mutex::new(DepGraph::default())),
        hashes: Arc::new(Mutex::new(HashCache::default())),
        local_sem: Arc::new(super::capacity::Capacity::new(1)),
        resources: crate::resources::Resources::default(),
        queued_local: AtomicU32::new(0),
        serving: AtomicU32::new(0),
        running_local: AtomicU32::new(0),
        running_remote: AtomicU32::new(0),
        counters: Mutex::new(BTreeMap::new()),
        running_history: Mutex::new(super::status::RunningHistory::new()),
        instance: rand::random(),
        activity: Mutex::new(Default::default()),
        invites: Mutex::new(Invites::load(dir).unwrap()),
        prep_sem: Semaphore::new(4),
        machine_test_sem: Semaphore::new(1),
        remote_build_sem: Arc::new(super::capacity::Capacity::new(
            super::RuntimeSettings::from(&cfg).remote_build_slots(),
        )),
        workspace_leases: Default::default(),
        build_history: Default::default(),
        status_tx,
        shutdown,
        listen_addr: "127.0.0.1:0".parse().unwrap(),
        inbound: InboundLimits::new(MAX_INBOUND, MAX_UNAUTHENTICATED),
        allow_loopback_gossip: true,
        dialbacks: Mutex::new(HashMap::new()),
        dialback_sem: Arc::new(Semaphore::new(MAX_DIALBACKS)),
        dial_back_inflight: Arc::new(Semaphore::new(MAX_DIALBACK_INFLIGHT_TOTAL)),
        logged_unknown_deps: Mutex::new(HashSet::new()),
        inbound_refused_log: RateLimitedLog::new(Duration::from_secs(10)),
        dialback_refused_log: RateLimitedLog::new(Duration::from_secs(10)),
        ipc_refused_log: RateLimitedLog::new(Duration::from_secs(10)),
        host_triple: "x86_64-pc-windows-msvc".into(),
        tls,
        id,
        live_settings: Mutex::new(super::RuntimeSettings::from(&cfg)),
        settings_reload: Mutex::new(()),
        settings_changed: tokio::sync::Notify::new(),
        cache_maintenance: tokio::sync::Notify::new(),
        cfg,
        data_dir: dir.to_path_buf(),
    })
}

pub(crate) fn test_farm_identities(
    dir_a: &Path,
    name_a: &str,
    name_b: &str,
) -> (Identity, Identity) {
    let id_a = farm::create(dir_a, name_a).unwrap();
    let kp_b = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let node_b_id = NodeId([0x42; 16]);
    let cert_b = farm::sign_node_cert(&id_a, name_b, node_b_id, kp_b.public_key_raw()).unwrap();
    let id_b = Identity {
        node_id: node_b_id,
        node_name: name_b.into(),
        node_key_der: kp_b.serialize_der(),
        node_cert_der: cert_b,
        ca_cert_der: id_a.ca_cert_der.clone(),
        ca_key_der: None,
        blob_key: [7; 32],
        cache_key: id_a.cache_key,
    };
    (id_a, id_b)
}

/// CF-40 (M2): the responder releases its `dialback_sem` permit once the
/// first request (`Reserve`) arrives, so a 32-slot peer can serve more than
/// `MAX_DIALBACKS` (16) concurrent dialed-back jobs without dropping the 17th.
#[tokio::test]
async fn dial_back_permits_more_than_max_dialbacks_concurrent_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_a = tmp.path().join("a");
    let dir_b = tmp.path().join("b");
    let (id_a, id_b) = test_farm_identities(&dir_a, "submitter", "worker");
    let node_a = make_test_node(&dir_a, id_a, 4);
    let node_b = make_test_node(&dir_b, id_b, 24);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_a = listener.local_addr().unwrap().to_string();
    let listen_task = tokio::spawn(node_a.clone().peer_listener(listener));

    // Wire control path: DialBack messages from A invoke B's `dial_back`.
    let (ctrl_tx, mut ctrl_rx) = tokio::sync::mpsc::channel(64);
    let a_id = node_a.id.node_id;
    let b_id = node_b.id.node_id;
    {
        let mut st_b = PeerState::new(PeerInfo {
            node_id: b_id,
            node_name: "worker".into(),
            addrs: Vec::new(),
            last_seen: unix_now(),
        });
        st_b.conns = 1;
        st_b.ctrl.push((1, ctrl_tx));
        node_a.peers.insert_test_peer(st_b);
    }
    {
        let st_a = PeerState::new(PeerInfo {
            node_id: a_id,
            node_name: "submitter".into(),
            addrs: vec![addr_a],
            last_seen: unix_now(),
        });
        node_b.peers.insert_test_peer(st_a);
    }
    let nb = node_b.clone();
    let ctrl_pump = tokio::spawn(async move {
        while let Some(m) = ctrl_rx.recv().await {
            if let Message::DialBack { token } = m {
                nb.dial_back(a_id, token);
            }
        }
    });

    // Hold 20 (> MAX_DIALBACKS = 16) simultaneous dialed-back reserved sessions.
    let mut held = Vec::new();
    for i in 0..(MAX_DIALBACKS + 4) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut link = match node_a.dial_back_link(b_id, deadline).await {
            crate::submitter::DialBackOutcome::Connected(l) => l,
            _ => panic!("dial-back #{i} failed (MAX_DIALBACKS={MAX_DIALBACKS})"),
        };
        link.send(Message::Reserve {
            job_id: crate::proto::JobId([i as u8; 16]),
        })
        .await
        .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(5), link.recv())
            .await
            .expect("reserve reply timeout")
            .expect("reserve reply eof");
        assert!(
            matches!(reply, Message::Reserved { .. }),
            "expected Reserved on session #{i}, got {reply:?}"
        );
        held.push(link);
    }
    assert_eq!(held.len(), MAX_DIALBACKS + 4);

    drop(held);
    node_a.shutdown.cancel();
    node_b.shutdown.cancel();
    ctrl_pump.abort();
    let _ = tokio::time::timeout(Duration::from_secs(2), listen_task).await;
}

/// CF-40 (M1): saturating one peer's per-peer dial-back slots must neither
/// starve another healthy peer's global slots nor mark the queued peer
/// `Failing`.
#[tokio::test]
async fn dial_back_queue_timeout_does_not_starve_other_peer_or_mark_failing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_a = tmp.path().join("a");
    let id_a = farm::create(&dir_a, "submitter").unwrap();
    let node = make_test_node(&dir_a, id_a, 4);

    let peer_x = NodeId([1; 16]);
    let peer_y = NodeId([2; 16]);
    let (tx_x, _rx_x) = tokio::sync::mpsc::channel(16);
    let (tx_y, mut rx_y) = tokio::sync::mpsc::channel(16);
    let held_x_permits: Vec<_> = {
        let mut sx = PeerState::new(PeerInfo {
            node_id: peer_x,
            node_name: "busy-x".into(),
            addrs: Vec::new(),
            last_seen: unix_now(),
        });
        sx.conns = 1;
        sx.reach = Reach::DialBack;
        sx.direct_failed_until = Some(Instant::now() + Duration::from_secs(300));
        sx.ctrl.push((1, tx_x));
        let sem_x = sx.dial_back_sem.clone();
        node.peers.insert_test_peer(sx);

        let mut sy = PeerState::new(PeerInfo {
            node_id: peer_y,
            node_name: "healthy-y".into(),
            addrs: Vec::new(),
            last_seen: unix_now(),
        });
        sy.conns = 1;
        sy.reach = Reach::DialBack;
        sy.ctrl.push((2, tx_y));
        node.peers.insert_test_peer(sy);

        // Exhaust all per-peer permits for X, leaving global permits untouched.
        (0..MAX_DIALBACK_INFLIGHT_PER_PEER)
            .map(|_| sem_x.clone().try_acquire_owned().unwrap())
            .collect()
    };

    // Queue several tasks behind X's per-peer semaphore; because per-peer is
    // acquired first, none of them may take global permits.
    let mut x_waiters = Vec::new();
    for _ in 0..4 {
        let n = node.clone();
        x_waiters.push(tokio::spawn(async move {
            n.dial_back_link(
                peer_x,
                tokio::time::Instant::now() + Duration::from_millis(300),
            )
            .await
        }));
    }
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(
        node.dial_back_inflight.available_permits(),
        MAX_DIALBACK_INFLIGHT_TOTAL,
        "waiters on peer X must not hold global permits"
    );

    // Peer Y can immediately send its DialBack without waiting for X.
    let ny = node.clone();
    let y_task = tokio::spawn(async move {
        ny.dial_back_link(peer_y, tokio::time::Instant::now() + Duration::from_secs(2))
            .await
    });
    let got = tokio::time::timeout(Duration::from_millis(500), rx_y.recv())
        .await
        .expect("peer Y was starved by peer X waiters")
        .expect("channel open");
    assert!(matches!(got, Message::DialBack { .. }));
    y_task.abort();

    // Peer X waiters finish with QueueTimeout, and open_job_link does NOT
    // mark peer X `Failing` on repeated QueueTimeouts.
    for w in x_waiters {
        assert!(matches!(
            w.await.unwrap(),
            crate::submitter::DialBackOutcome::QueueTimeout
        ));
    }
    let live = crate::submitter::Liveness::new();
    for i in 0..3 {
        let got = node
            .open_job_link(
                peer_x,
                crate::proto::JobId([i; 16]),
                &live,
                tokio::time::Instant::now() + Duration::from_millis(120),
            )
            .await;
        assert!(got.is_none());
    }
    let st_x = node.peers.test_peer(peer_x).unwrap();
    assert_eq!(
        st_x.reach,
        Reach::DialBack,
        "local queue timeouts must not mark a healthy peer Failing"
    );
    assert_eq!(st_x.reach_failures, 0);
    drop(held_x_permits);
}

/// CF-40 (M2, MINOR 4, MINOR 5): duplicate control connects do not clear
/// `Failing`, reconnecting after offline resets it, and `probe_peer`
/// recovers `Failing` -> `DialBack` without inflating the `dialbacks` stat.
#[tokio::test]
async fn peer_connected_resets_failing_only_on_reconnect_and_probe_peer_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_a = tmp.path().join("a");
    let dir_b = tmp.path().join("b");
    let (id_a, id_b) = test_farm_identities(&dir_a, "submitter", "worker");
    let node_a = make_test_node(&dir_a, id_a, 4);
    let node_b = make_test_node(&dir_b, id_b, 4);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_a = listener.local_addr().unwrap().to_string();
    let listen_task = tokio::spawn(node_a.clone().peer_listener(listener));

    let a_id = node_a.id.node_id;
    let b_id = node_b.id.node_id;
    node_a.peer_connected(b_id, "worker", "x86_64-pc-windows-msvc");
    node_a
        .peers
        .test_failing(b_id, Instant::now() + Duration::from_secs(60), 2);
    // Duplicate control connection while already online keeps `Failing`.
    node_a.peer_connected(b_id, "worker", "x86_64-pc-windows-msvc");
    assert_eq!(node_a.peers.test_peer(b_id).unwrap().reach, Reach::Failing);

    // Full disconnect (conns -> 0) then reconnect resets `Failing` -> `Untried`.
    node_a.peer_disconnected(b_id);
    node_a.peer_disconnected(b_id);
    node_a.peer_connected(b_id, "worker", "x86_64-pc-windows-msvc");
    assert_eq!(node_a.peers.test_peer(b_id).unwrap().reach, Reach::Untried);

    // Mark `Failing` again (with direct failed) and recover via `probe_peer`.
    let (ctrl_tx, mut ctrl_rx) = tokio::sync::mpsc::channel(16);
    node_a
        .peers
        .test_probe_control(b_id, ctrl_tx, Instant::now());
    node_b.peers.insert_test_peer(PeerState::new(PeerInfo {
        node_id: a_id,
        node_name: "submitter".into(),
        addrs: vec![addr_a],
        last_seen: unix_now(),
    }));
    let nb = node_b.clone();
    let ctrl_pump = tokio::spawn(async move {
        while let Some(m) = ctrl_rx.recv().await {
            if let Message::DialBack { token } = m {
                nb.dial_back(a_id, token);
            }
        }
    });

    node_a.clone().probe_peer(b_id).await;
    {
        let p = node_a.peers.test_peer(b_id).unwrap();
        assert_eq!(
            p.reach,
            Reach::DialBack,
            "probe_peer must recover reachability"
        );
        assert!(!p.probing, "ProbeGuard must clear probing flag");
    }
    let dialbacks = node_a
        .counters_snapshot()
        .into_iter()
        .find(|(k, _)| k == "dialbacks")
        .map(|(_, v)| v)
        .unwrap_or(0);
    assert_eq!(dialbacks, 0, "probe_peer must not inflate dialbacks stat");

    node_a.shutdown.cancel();
    node_b.shutdown.cancel();
    ctrl_pump.abort();
    let _ = tokio::time::timeout(Duration::from_secs(2), listen_task).await;
}

#[test]
fn rate_limited_log_suppresses_burst_and_reports_count() {
    let rl = RateLimitedLog::new(Duration::from_millis(50));
    assert_eq!(rl.allow(), Some(0));
    assert_eq!(rl.allow(), None);
    assert_eq!(rl.allow(), None);
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(rl.allow(), Some(2));
}

#[tokio::test]
async fn capacity_reload_drains_active_jobs_and_releases_local_waiters() {
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = test_farm_identities(dir.path(), "capacity", "peer");
    let node = make_test_node(dir.path(), id, 2);
    let first = node.reserve_slot().unwrap();
    let second = node.reserve_slot().unwrap();
    let local = node.local_sem.try_acquire().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "slots = 1\nlocal_slots = 2\n",
    )
    .unwrap();
    let waiting = node.local_sem.wait_until_available();
    tokio::pin!(waiting);
    // Poll once before reloading to exercise the wakeup of an existing waiter.
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(
            std::future::Future::poll(waiting.as_mut(), cx).is_pending()
        ))
        .await
    );
    node.reload_settings().unwrap();
    tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .unwrap();
    assert_eq!(node.own_status().slots_total, 1);
    assert_eq!(node.own_status().slots_busy, 2);
    assert!(node.reserve_slot().is_none());
    drop(first);
    assert!(node.reserve_slot().is_none());
    drop(second);
    assert!(node.reserve_slot().is_some());
    let waiting_node = node.clone();
    let waiter = tokio::spawn(async move {
        waiting_node.local_sem.wait_until_available().await;
        waiting_node.local_sem.try_acquire().unwrap()
    });
    let extra = tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .unwrap()
        .unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "slots = 3\nlocal_slots = 1\naccept_remote_jobs = false\n",
    )
    .unwrap();
    node.reload_settings().unwrap();
    assert!(!node.own_status().accepting);
    assert!(node.reserve_slot().is_none());
    assert_eq!(node.local_sem.available_permits(), 0);
    drop(local);
    assert_eq!(node.local_sem.available_permits(), 0);
    drop(extra);
    assert_eq!(node.local_sem.available_permits(), 1);
    std::fs::write(dir.path().join("config.toml"), "local_slots = 'broken'\n").unwrap();
    assert!(node.reload_settings().is_err());
    assert_eq!(node.own_status().slots_total, 3);
}

#[tokio::test]
async fn authenticated_reload_acknowledges_active_values_and_rejects_bad_config() {
    use crate::transport::FramedConn;
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = test_farm_identities(dir.path(), "settings", "peer");
    let node = make_test_node(dir.path(), id, 2);
    let (listener, token) = crate::ipc::bind(dir.path()).await.unwrap();
    let handler = tokio::spawn(node.clone().ipc_listener(listener, token));
    std::fs::write(
        dir.path().join("config.toml"),
        "slots = 5\nlocal_slots = 3\nbuild_mode = 'prefer_local'\nproc_macro_policy = 'strict'\n",
    )
    .unwrap();
    let port: u16 = std::fs::read_to_string(crate::ipc::port_path(dir.path()))
        .unwrap()
        .parse()
        .unwrap();
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut unauthenticated = FramedConn::new(tcp);
    unauthenticated
        .send(&Message::ReloadSettings)
        .await
        .unwrap();
    assert!(unauthenticated.recv().await.unwrap().is_none());
    assert_eq!(node.own_status().slots_total, 2);
    let mut client = crate::ipc::connect(dir.path()).await.unwrap();
    client.send(&Message::ReloadSettings).await.unwrap();
    assert_eq!(
        client.recv().await.unwrap(),
        Some(Message::SettingsReloaded)
    );
    assert_eq!(node.own_status().slots_total, 5);
    assert!(
        node.counters_snapshot()
            .contains(&("proc_macro_strict".into(), 1))
    );
    assert!(
        node.counters_snapshot()
            .contains(&("local_slots".into(), 3))
    );
    assert_eq!(
        node.settings().build_mode,
        crate::config::BuildMode::PreferLocal
    );
    std::fs::write(dir.path().join("config.toml"), "slots = 'bad'\n").unwrap();
    client.send(&Message::ReloadSettings).await.unwrap();
    assert!(matches!(
        client.recv().await.unwrap(),
        Some(Message::Error { .. })
    ));
    assert_eq!(node.own_status().slots_total, 5);
    node.shutdown.cancel();
    handler.await.unwrap();
}

#[tokio::test]
async fn live_cache_policy_preserves_results_and_evicts_to_new_limits_without_losing_pins() {
    use crate::proto::{BlobHash, ClientPath, PathStyle};
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = test_farm_identities(dir.path(), "cache", "peer");
    let node = make_test_node(dir.path(), id, 2);
    let path = dir.path().join("config.toml");
    assert!(!node.cache_enabled());
    std::fs::write(
        &path,
        "slots = 2\ncache = true\ncache_max_gb = 2\ncache_entries_max_gb = 3\n",
    )
    .unwrap();
    node.reload_settings().unwrap();
    assert!(
        node.cache_enabled(),
        "turning caching on must open the store without restarting"
    );
    let cache = node.active_cache().unwrap();
    let hash = BlobHash::of(b"result");
    cache.put_blob(&hash, b"result").unwrap();
    let key = crate::ccache::CacheKey([19; 32]);
    let entry = crate::ccache::Entry {
        format: crate::ccache::CACHE_FORMAT,
        key: key.0,
        crate_name: "cached".into(),
        created: 0,
        cache_paths: Vec::new(),
        outputs: vec![crate::ccache::EntryOutput {
            path: ClientPath::parse(PathStyle::Posix, "/output/lib.rlib").unwrap(),
            hash,
            size: 6,
        }],
        lines: vec![],
    };
    cache.store(&key, &entry).unwrap();
    std::fs::write(
        &path,
        "cache = false\ncache_max_gb = 2\ncache_entries_max_gb = 3\n",
    )
    .unwrap();
    node.reload_settings().unwrap();
    assert!(!node.cache_enabled());
    assert!(node.active_cache().is_none());
    assert_eq!(
        cache.lookup(&key),
        Some(entry.clone()),
        "disabling must keep existing results"
    );
    std::fs::write(
        &path,
        "cache = true\ncache_max_gb = 2\ncache_entries_max_gb = 3\n",
    )
    .unwrap();
    node.reload_settings().unwrap();
    assert!(
        Arc::ptr_eq(&cache, &node.active_cache().unwrap()),
        "reuse the open store and its key"
    );
    assert_eq!(node.active_cache().unwrap().lookup(&key), Some(entry));
    let input = crate::proto::BlobHash::of(b"running job input");
    let unused = crate::proto::BlobHash::of(b"unused input");
    node.store
        .put(
            node.id.node_id,
            &node.id.blob_key,
            &input,
            b"running job input",
        )
        .unwrap();
    node.store
        .put(node.id.node_id, &node.id.blob_key, &unused, b"unused input")
        .unwrap();
    let pin = node.store.pin(node.id.node_id, [input]);
    std::fs::write(
        &path,
        "cache = true\ncache_max_gb = 0\ncache_entries_max_gb = 0\n",
    )
    .unwrap();
    node.reload_settings().unwrap();
    node.start_cache_maintenance();
    tokio::time::timeout(Duration::from_secs(3), async {
        while node.store.has(node.id.node_id, &unused) || cache.lookup(&key).is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        node.store.has(node.id.node_id, &input),
        "live cleanup must preserve active pins"
    );
    assert!(
        node.counters_snapshot()
            .contains(&("cache_entries_max_gb".into(), 0))
    );
    drop(pin);
    node.evict_caches();
    assert!(!node.store.has(node.id.node_id, &input));
    std::fs::write(&path, "cache = true\nretain_blobs = false\n").unwrap();
    node.reload_settings().unwrap();
    assert!(
        !node.cache_enabled(),
        "retention off must disable all result-cache operations"
    );
    node.tasks.finish().await;
}

#[test]
fn cache_open_failure_does_not_partially_publish_runtime_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = test_farm_identities(dir.path(), "cache", "peer");
    let node = make_test_node(dir.path(), id, 2);
    std::fs::write(dir.path().join("config.toml"), "slots = 7\ncache = true\n").unwrap();
    std::fs::write(
        dir.path().join(crate::ccache::LOCATION_FILE),
        "relative/broken",
    )
    .unwrap();
    assert!(node.reload_settings().is_err());
    assert_eq!(node.own_status().slots_total, 2);
    assert!(!node.settings().cache);
    assert!(node.cache_store().is_none());
}

#[test]
fn input_reuse_support_is_reported_before_any_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let identity = crate::farm::create(dir.path(), "reuse").unwrap();
    let node = make_test_node(dir.path(), identity, 1);
    assert!(
        node.counters_snapshot()
            .contains(&("input_reuse_supported".into(), 1))
    );
}

#[test]
fn shutdown_rejects_new_remote_reservations() {
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = test_farm_identities(dir.path(), "idle-update", "peer");
    let node = make_test_node(dir.path(), id, 1);
    node.shutdown.cancel();
    assert!(
        node.reserve_slot().is_none(),
        "a stopping node must reject new jobs"
    );
}
