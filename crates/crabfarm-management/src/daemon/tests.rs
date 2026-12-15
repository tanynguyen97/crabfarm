use super::*;

#[test]
fn no_node_means_not_running_and_stop_is_a_noop() {
    let d = tempfile::tempdir().unwrap();
    assert!(!node_running(d.path()));
    assert!(!stop_node(d.path(), Duration::from_secs(1)).unwrap());
}

#[test]
fn the_probe_creates_nothing() {
    let d = tempfile::tempdir().unwrap();
    let missing = d.path().join("not-yet/data");
    assert!(!node_running(&missing));
    assert!(!missing.exists());
    let empty = d.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert!(!node_running(&empty));
    assert!(!empty.join("node.lock").exists());
}

#[test]
fn a_released_lock_is_not_running() {
    let d = tempfile::tempdir().unwrap();
    drop(node::NodeLock::acquire(d.path()).unwrap());
    assert!(!node_running(d.path()));
}

#[test]
fn a_held_lock_counts_as_running() {
    let d = tempfile::tempdir().unwrap();
    let _lock = node::NodeLock::acquire(d.path()).unwrap();
    assert!(node_running(d.path()));
}

#[test]
fn stop_waits_for_a_starting_node_to_publish_authenticated_ipc() {
    let d = tempfile::tempdir().unwrap();
    let lock = node::NodeLock::acquire(d.path()).unwrap();
    let home = d.path().to_owned();
    let server = std::thread::spawn(move || {
        let _lock = lock;
        std::thread::sleep(Duration::from_millis(300));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (listener, token) = ipc::bind(&home).await.unwrap();
                let (socket, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
                let mut conn = crabfarm_net::transport::FramedConn::new(socket);
                assert_eq!(
                    ipc::authenticate(&mut conn, &token).await,
                    ipc::Auth::Accepted
                );
                assert!(matches!(
                    conn.recv().await.unwrap(),
                    Some(Message::Shutdown)
                ));
                ipc::unpublish(&home);
            });
    });
    let stopped = stop_node(d.path(), Duration::from_secs(2));
    let served = server.join();
    assert!(stopped.unwrap());
    served.unwrap();
}

#[test]
fn stop_reaches_a_starting_node_on_the_startup_endpoint() {
    // A node still starting (no readiness IPC yet) must stop promptly via
    // its shutdown-only startup endpoint, without ipc.port ever appearing.
    let d = tempfile::tempdir().unwrap();
    let lock = node::NodeLock::acquire(d.path()).unwrap();
    let home = d.path().to_owned();
    let server = std::thread::spawn(move || {
        let _lock = lock;
        std::thread::sleep(Duration::from_millis(300));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (listener, token) = ipc::bind_startup(&home).await.unwrap();
                let (socket, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
                let mut conn = crabfarm_net::transport::FramedConn::new(socket);
                assert_eq!(
                    ipc::authenticate(&mut conn, &token).await,
                    ipc::Auth::Accepted
                );
                assert!(matches!(
                    conn.recv().await.unwrap(),
                    Some(Message::Shutdown)
                ));
                ipc::unpublish_startup(&home);
            });
    });
    let started = Instant::now();
    let stopped = stop_node(d.path(), Duration::from_secs(5));
    let served = server.join();
    assert!(stopped.unwrap());
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "stop must not wait out the startup endpoint's listener"
    );
    served.unwrap();
    assert!(
        !ipc::port_path(d.path()).exists(),
        "readiness discovery must stay unpublished for a starting node"
    );
}

#[test]
fn stop_accepts_startup_exit_without_ipc_and_bounds_unreachable_ownership() {
    let d = tempfile::tempdir().unwrap();
    let lock = node::NodeLock::acquire(d.path()).unwrap();
    let server = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        drop(lock);
    });
    assert!(stop_node(d.path(), Duration::from_secs(2)).unwrap());
    server.join().unwrap();
    let _lock = node::NodeLock::acquire(d.path()).unwrap();
    let started = Instant::now();
    assert!(stop_node(d.path(), Duration::from_millis(200)).is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(node_running(d.path()));
}
