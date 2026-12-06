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
    assert!(!NodeLock::is_held(dir.path()));
}
