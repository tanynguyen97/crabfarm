use super::*;
use std::time::Duration;

#[test]
fn handler_is_injected_and_arbitrary_errors_are_classified_not_exposed() {
    let worker = Worker::spawn(|_| anyhow::bail!("fixture-only private error"));
    for (request, snapshot) in [
        (Request::Snapshot, true),
        (Request::Diagnostics(None), false),
    ] {
        assert!(worker.try_send(request).is_ok());
        let reply = worker
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert!(matches!(
            (reply, snapshot),
            (Err(Failure::Snapshot), true) | (Err(Failure::Diagnostics), false)
        ));
    }
}

#[test]
fn transport_reports_queue_full_and_disconnect_without_blocking() {
    let (worker, requests, _replies) = Worker::for_test();
    assert!(worker.try_send(Request::Snapshot).is_ok());
    assert!(matches!(
        worker.try_send(Request::Cache),
        Err(TrySendError::Full(_))
    ));
    drop(requests);
    assert!(matches!(
        worker.try_send(Request::Cache),
        Err(TrySendError::Disconnected(_))
    ));
}

#[test]
fn completion_signal_wakes_idle_ui_and_draining_clears_it() {
    let worker = Worker::spawn(|_| Ok(Reply::Done("fixture")));
    let signal = worker.wake_signal();
    assert!(!signal.load(Ordering::Acquire));
    worker
        .try_send(Request::Snapshot)
        .unwrap_or_else(|_| panic!("fixture request rejected"));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !signal.load(Ordering::Acquire) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(matches!(worker.try_recv(), Ok(Ok(Reply::Done("fixture")))));
    assert!(matches!(worker.try_recv(), Err(TryRecvError::Empty)));
    assert!(!signal.load(Ordering::Acquire));
}

#[test]
fn cache_location_errors_are_classified_without_private_error_text() {
    let worker = Worker::spawn(|_| anyhow::bail!("fixture private path"));
    assert!(
        worker
            .try_send(Request::ChangeCache {
                path: std::path::absolute("fixture-cache").unwrap(),
                mode: crabfarm::cache_admin::ChangeMode::Migrate,
            })
            .is_ok()
    );
    let reply = worker
        .receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert!(matches!(reply, Err(Failure::CacheLocation)));
}

#[test]
fn repository_routing_errors_never_expose_raw_diagnostics() {
    let worker = Worker::spawn(|_| anyhow::bail!("private path, environment, key or token"));
    let path = std::path::absolute("fixture-repository").unwrap();
    for (request, enabling) in [
        (Request::RouteStatus(path.clone()), false),
        (
            Request::RouteEnable {
                path,
                enabled: true,
            },
            true,
        ),
    ] {
        assert!(worker.try_send(request).is_ok());
        let result = worker
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert!(matches!(
            (result, enabling),
            (Err(Failure::RoutingStatus), false) | (Err(Failure::RouteEnable), true)
        ));
    }
}

#[test]
fn machine_test_errors_are_distinct_from_generic_operations() {
    let worker = Worker::spawn(|_| anyhow::bail!("private path, environment, key or token"));
    assert!(
        worker
            .try_send(Request::MachineTest {
                peer: crabfarm::proto::NodeId([7; 16]),
                reverse: false,
            })
            .is_ok()
    );
    let reply = worker
        .receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert!(matches!(reply, Err(Failure::MachineTest)));
}
