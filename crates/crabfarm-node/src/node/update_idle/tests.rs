use super::*;

#[test]
fn idle_shutdown_requires_five_minutes_and_no_admitted_work() {
    let idle = Arc::new(UpdateIdle::new());
    let shutdown = CancellationToken::new();
    let threshold = Duration::from_secs(crabfarm_protocol::proto::AUTO_UPDATE_IDLE_SECS);
    assert!(!idle.stop_if_idle(&shutdown, threshold));
    super::super::lock(&idle.0).idle_since = Instant::now() - threshold;
    let first = idle.admit(&shutdown).unwrap();
    let second = idle.admit(&shutdown).unwrap();
    assert_eq!(idle.idle_seconds(), 0);
    assert!(!idle.stop_if_idle(&shutdown, threshold));
    drop(first);
    assert!(!idle.stop_if_idle(&shutdown, threshold));
    drop(second);
    assert!(
        !idle.stop_if_idle(&shutdown, threshold),
        "completion resets the idle clock"
    );
    super::super::lock(&idle.0).idle_since = Instant::now() - threshold;
    assert!(idle.stop_if_idle(&shutdown, threshold));
    assert!(idle.admit(&shutdown).is_none());
}
