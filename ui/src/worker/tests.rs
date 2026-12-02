use super::*;
use std::time::Duration;

#[test]
fn handler_is_injected_and_arbitrary_errors_are_classified_not_exposed() {
    let worker = Worker::spawn(|_| anyhow::bail!("fixture-only private error"));
    for (request, snapshot) in [(Request::Snapshot, true), (Request::Diagnostics, false)] {
        assert!(worker.try_send(request).is_ok());
        let reply = worker
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert!(matches!(
            (reply, snapshot),
            (Err(Failure::Snapshot), true) | (Err(Failure::Operation), false)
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
