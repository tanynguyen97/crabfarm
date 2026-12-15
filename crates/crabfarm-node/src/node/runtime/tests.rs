use super::*;
use std::io::{Error, ErrorKind};
use std::sync::atomic::{AtomicUsize, Ordering};

#[tokio::test]
async fn a_late_network_address_is_retried_until_the_listener_is_ready() {
    let attempts = AtomicUsize::new(0);
    let listener = bind_with_retry(
        "127.0.0.1:0",
        &CancellationToken::new(),
        Duration::from_secs(1),
        Duration::from_millis(1),
        || {
            let attempt = attempts.fetch_add(1, Ordering::Relaxed);
            async move {
                if attempt < 2 {
                    Err(Error::new(
                        ErrorKind::AddrNotAvailable,
                        "interface not ready",
                    ))
                } else {
                    tokio::net::TcpListener::bind("127.0.0.1:0").await
                }
            }
        },
    )
    .await
    .expect("startup should survive an interface that appears after sign-in")
    .expect("startup was not cancelled");
    assert!(listener.local_addr().unwrap().ip().is_loopback());
    assert_eq!(attempts.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn a_missing_address_times_out_with_the_original_socket_error() {
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        bind_with_retry(
            "192.0.2.1:47070",
            &CancellationToken::new(),
            Duration::from_millis(10),
            Duration::from_millis(1),
            || std::future::ready(Err::<(), _>(Error::from(ErrorKind::AddrNotAvailable))),
        ),
    )
    .await
    .expect("startup retries must be bounded");
    assert_eq!(result.unwrap_err().kind(), ErrorKind::AddrNotAvailable);
}

#[tokio::test]
async fn permanent_bind_errors_are_returned_without_retrying() {
    for kind in [
        ErrorKind::AddrInUse,
        ErrorKind::PermissionDenied,
        ErrorKind::InvalidInput,
    ] {
        let attempts = AtomicUsize::new(0);
        let result = bind_with_retry(
            "127.0.0.1:47070",
            &CancellationToken::new(),
            Duration::from_secs(120),
            Duration::from_secs(1),
            || {
                attempts.fetch_add(1, Ordering::Relaxed);
                std::future::ready(Err::<(), _>(Error::from(kind)))
            },
        )
        .await;
        assert_eq!(result.unwrap_err().kind(), kind);
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test]
async fn shutdown_interrupts_the_wait_for_an_interface() {
    let shutdown = CancellationToken::new();
    let cancel = shutdown.clone();
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        bind_with_retry(
            "192.0.2.1:47070",
            &shutdown,
            Duration::from_secs(120),
            Duration::from_secs(1),
            || {
                cancel.cancel();
                std::future::ready(Err::<(), _>(Error::from(ErrorKind::AddrNotAvailable)))
            },
        ),
    )
    .await
    .expect("shutdown must interrupt startup immediately")
    .expect("shutdown is a clean exit");
    assert!(result.is_none());
}

#[tokio::test]
async fn shutdown_abandons_a_blocked_toolchain_scan() {
    let shutdown = CancellationToken::new();
    let blocked = tokio::task::spawn_blocking(|| {
        std::thread::sleep(Duration::from_secs(5));
        7
    });
    let cancel = shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        await_until_shutdown(&shutdown, blocked),
    )
    .await
    .expect("shutdown must not wait for the blocked scan to finish");
    assert!(result.is_none(), "a cancelled scan yields no toolchains");
}

#[tokio::test]
async fn await_until_shutdown_returns_a_completed_scan() {
    let done = tokio::task::spawn_blocking(|| 7);
    let result = await_until_shutdown(&CancellationToken::new(), done)
        .await
        .expect("a finished scan is handed back");
    assert_eq!(result.unwrap(), 7);
}

#[tokio::test]
async fn startup_ipc_refuses_work_but_honors_authenticated_shutdown() {
    use crate::proto::{Message, PROTO_VERSION};

    let dir = tempfile::tempdir().unwrap();
    let (listener, token) = ipc::bind_startup(dir.path()).await.unwrap();
    assert!(
        !ipc::port_path(dir.path()).exists(),
        "ipc.port must stay unpublished until the node is fully ready"
    );
    let port = listener.local_addr().unwrap().port();
    let shutdown = CancellationToken::new();
    let server = tokio::spawn(serve_startup_shutdown(listener, token, shutdown.clone()));

    // An unauthenticated connection learns nothing and cannot stop the node.
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut stranger = crate::transport::FramedConn::new(tcp);
    stranger
        .send(&Message::IpcAuth {
            token: [0; 32],
            proto: PROTO_VERSION,
        })
        .await
        .unwrap();
    stranger.send(&Message::Shutdown).await.unwrap();
    let refused = tokio::time::timeout(Duration::from_secs(2), stranger.recv()).await;
    assert!(
        matches!(refused, Ok(Ok(None)) | Ok(Err(_)) | Err(_)),
        "an unauthenticated connection must be dropped, got {refused:?}"
    );
    assert!(!shutdown.is_cancelled());

    // Authenticated work (and an idle-only stop) is refused while starting:
    // an explicit error, not a bare close the caller could mistake for an
    // accepted idle shutdown.
    for request in [Message::QueryStatus, Message::ShutdownIfIdle] {
        let mut conn = ipc::connect_startup(dir.path()).await.unwrap();
        conn.send(&request).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(2), conn.recv())
            .await
            .expect("starting node must answer promptly")
            .unwrap();
        assert!(
            matches!(reply, Some(Message::Error { .. })),
            "{request:?} during startup must be refused, got {reply:?}"
        );
        assert!(
            !shutdown.is_cancelled(),
            "{request:?} must not stop startup"
        );
    }

    // Authenticated shutdown cancels startup at once and ends the listener.
    let mut conn = ipc::connect_startup(dir.path()).await.unwrap();
    conn.send(&Message::Shutdown).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), shutdown.cancelled())
        .await
        .expect("startup shutdown must cancel promptly");
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .expect("startup listener must end after shutdown")
        .unwrap();
}

#[tokio::test]
async fn failed_readiness_publication_leaves_no_discovery_marker() {
    let dir = tempfile::tempdir().unwrap();
    farm::create(dir.path(), "startup-regression").unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "listen = '127.0.0.1:0'\nmdns = false\ncache = false\n",
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("listen.addr")).unwrap();
    let shutdown = CancellationToken::new();
    let lock = NodeLock::acquire(dir.path()).unwrap();
    let result = run(dir.path().to_owned(), shutdown, lock).await;
    assert!(result.is_err());
    assert!(!ipc::port_path(dir.path()).exists());
    assert!(!ipc::startup_port_path(dir.path()).exists());
    assert!(!NodeLock::is_held(dir.path()));
}
