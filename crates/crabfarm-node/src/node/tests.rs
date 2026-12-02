use super::*;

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

type Book = Arc<Mutex<HashMap<NodeId, PeerState>>>;

fn book_with_control_link() -> (Book, NodeId, tokio::sync::mpsc::Receiver<Message>) {
    let id = NodeId([5; 16]);
    let mut st = PeerState::new(PeerInfo {
        node_id: id,
        node_name: "p".into(),
        addrs: Vec::new(),
        last_seen: 0,
    });
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    st.ctrl.push((1, tx));
    let book = Arc::new(Mutex::new(HashMap::from([(id, st)])));
    (book, id, rx)
}

/// CF-30 P2.2: cache questions travel on the control connection, never
/// more than [`CACHE_ASKS_PER_PEER`] at a time to one peer; a further one
/// waits for a place and goes out when an answer frees one.
#[tokio::test]
async fn cache_asks_to_one_peer_are_capped_and_answered_by_key() {
    let (book, peer, mut wire) = book_with_control_link();
    let far = tokio::time::Instant::now() + Duration::from_secs(30);
    let keys: Vec<[u8; 32]> = (1..=5u8).map(|i| [i; 32]).collect();
    let mut asks = Vec::new();
    for k in &keys {
        let (book, k) = (book.clone(), *k);
        asks.push(tokio::spawn(async move {
            ask_over_control(&book, peer, k, far).await
        }));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut sent = Vec::new();
    while let Ok(Message::CacheQuery { key }) = wire.try_recv() {
        sent.push(key);
    }
    assert_eq!(sent.len(), 2, "never more than two asks in flight");
    // An answer (matched by key) frees a place for the next question.
    answer_waiters(&book, peer, sent[0], Some(7));
    answer_waiters(&book, peer, sent[1], None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut more = Vec::new();
    while let Ok(Message::CacheQuery { key }) = wire.try_recv() {
        more.push(key);
    }
    assert_eq!(more.len(), 2, "two more went out after two answers");
    for k in &more {
        answer_waiters(&book, peer, *k, Some(1));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let last = match wire.try_recv() {
        Ok(Message::CacheQuery { key }) => key,
        other => panic!("the fifth question never went out: {other:?}"),
    };
    answer_waiters(&book, peer, last, None);
    let mut results = Vec::new();
    for a in asks {
        results.push(a.await.unwrap());
    }
    assert_eq!(results.iter().filter(|r| r.is_some()).count(), 5);
    let by_key = |k: [u8; 32]| results[keys.iter().position(|x| *x == k).unwrap()];
    assert_eq!(by_key(sent[0]), Some(Some(7)));
    assert_eq!(by_key(sent[1]), Some(None));
}

/// No control connection (or none that answers in time) is a miss, not a
/// new connection and not a hang.
#[tokio::test]
async fn a_cache_ask_without_an_answer_ends_at_its_deadline() {
    let (book, peer, _wire) = book_with_control_link();
    let soon = tokio::time::Instant::now() + Duration::from_millis(100);
    assert_eq!(ask_over_control(&book, peer, [1; 32], soon).await, None);
    assert!(!waiters(&book, peer), "R5: a timed-out ask left its waiter");
    lock(&book).get_mut(&peer).unwrap().ctrl.clear();
    let far = tokio::time::Instant::now() + Duration::from_secs(30);
    assert_eq!(ask_over_control(&book, peer, [2; 32], far).await, None);
    assert_eq!(
        ask_over_control(&book, NodeId([9; 16]), [2; 32], far).await,
        None,
        "unknown peer"
    );
}

fn waiters(book: &Book, peer: NodeId) -> bool {
    !lock(book).get(&peer).unwrap().cache_waiters.is_empty()
}

/// R5: a question that could not be sent (the control channel is full) or
/// whose asker was dropped leaves no waiter behind.
#[tokio::test]
async fn a_failed_or_abandoned_cache_ask_leaves_no_waiter() {
    let id = NodeId([6; 16]);
    let mut st = PeerState::new(PeerInfo {
        node_id: id,
        node_name: "p".into(),
        addrs: Vec::new(),
        last_seen: 0,
    });
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    tx.try_send(Message::Keepalive).unwrap(); // full: the next send fails
    st.ctrl.push((1, tx));
    let book: Book = Arc::new(Mutex::new(HashMap::from([(id, st)])));
    let far = tokio::time::Instant::now() + Duration::from_secs(30);
    assert_eq!(ask_over_control(&book, id, [1; 32], far).await, None);
    assert!(!waiters(&book, id), "a send failure left its waiter");

    // An ask that is aborted while it waits (its caller gave up).
    let (book, peer, _wire) = book_with_control_link();
    let b2 = book.clone();
    let task = tokio::spawn(async move { ask_over_control(&b2, peer, [3; 32], far).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(waiters(&book, peer), "the ask is waiting");
    task.abort();
    let _ = task.await;
    assert!(!waiters(&book, peer), "an aborted ask left its waiter");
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
        cleanup: crate::cleanup::Cleanup::new().unwrap(),
        ccache: None,
        cache_ask_sem: Arc::new(Semaphore::new(crate::submitter::CACHE_ASK_CONCURRENCY)),
        cache_serve_sem: Arc::new(Semaphore::new(crate::executor::SERVE_CACHE_LIMIT)),
        cache_fetch_sem: Arc::new(Semaphore::new(crate::submitter::CACHE_FETCH_CONCURRENCY)),
        cache_probe_sem: Arc::new(Semaphore::new(CACHE_PROBES)),
        store: BlobStore::open(&dir.join("cache"), 1 << 24).unwrap(),
        jobserver: NodeJobserver::new(slots.max(1)).unwrap(),
        toolchains: Toolchains::with_installed(dir, false, Vec::new()),
        peers: Mutex::new(HashMap::new()),
        book: Mutex::new(PeerBook::load(dir).unwrap()),
        dialers: Mutex::new(HashSet::new()),
        depgraph: Mutex::new(DepGraph::default()),
        hashes: Mutex::new(HashCache::default()),
        local_sem: Arc::new(Semaphore::new(1)),
        resources: crate::resources::Resources::default(),
        queued_local: AtomicU32::new(0),
        serving: AtomicU32::new(0),
        running_local: AtomicU32::new(0),
        running_remote: AtomicU32::new(0),
        counters: Mutex::new(BTreeMap::new()),
        activity: Mutex::new(Default::default()),
        invites: Mutex::new(Invites::load(dir).unwrap()),
        prep_sem: Semaphore::new(4),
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
        lock(&node_a.peers).insert(b_id, st_b);
    }
    {
        let st_a = PeerState::new(PeerInfo {
            node_id: a_id,
            node_name: "submitter".into(),
            addrs: vec![addr_a],
            last_seen: unix_now(),
        });
        lock(&node_b.peers).insert(a_id, st_a);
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
        let mut peers = lock(&node.peers);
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
        peers.insert(peer_x, sx);

        let mut sy = PeerState::new(PeerInfo {
            node_id: peer_y,
            node_name: "healthy-y".into(),
            addrs: Vec::new(),
            last_seen: unix_now(),
        });
        sy.conns = 1;
        sy.reach = Reach::DialBack;
        sy.ctrl.push((2, tx_y));
        peers.insert(peer_y, sy);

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
    let st_x = &lock(&node.peers)[&peer_x];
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
    {
        let mut peers = lock(&node_a.peers);
        let p = peers.get_mut(&b_id).unwrap();
        p.reach = Reach::Failing;
        p.reach_failures = 2;
        p.unreachable_until = Some(Instant::now() + Duration::from_secs(60));
    }
    // Duplicate control connection while already online keeps `Failing`.
    node_a.peer_connected(b_id, "worker", "x86_64-pc-windows-msvc");
    assert_eq!(lock(&node_a.peers)[&b_id].reach, Reach::Failing);

    // Full disconnect (conns -> 0) then reconnect resets `Failing` -> `Untried`.
    node_a.peer_disconnected(b_id);
    node_a.peer_disconnected(b_id);
    node_a.peer_connected(b_id, "worker", "x86_64-pc-windows-msvc");
    assert_eq!(lock(&node_a.peers)[&b_id].reach, Reach::Untried);

    // Mark `Failing` again (with direct failed) and recover via `probe_peer`.
    let (ctrl_tx, mut ctrl_rx) = tokio::sync::mpsc::channel(16);
    {
        let mut peers = lock(&node_a.peers);
        let p = peers.get_mut(&b_id).unwrap();
        p.reach = Reach::Failing;
        p.probing = true;
        p.direct_failed_until = Some(Instant::now() + Duration::from_secs(300));
        p.unreachable_until = Some(Instant::now() - Duration::from_secs(1));
        p.ctrl.push((1, ctrl_tx));
    }
    lock(&node_b.peers).insert(
        a_id,
        PeerState::new(PeerInfo {
            node_id: a_id,
            node_name: "submitter".into(),
            addrs: vec![addr_a],
            last_seen: unix_now(),
        }),
    );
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
        let p = &lock(&node_a.peers)[&b_id];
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
