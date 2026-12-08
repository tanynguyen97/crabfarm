use super::*;

#[test]
fn unchanged_timer_checks_do_not_emit_ui_messages() {
    let now = Instant::now();
    let gate = Gate {
        deadline: Arc::new(Mutex::new(Some(now + std::time::Duration::from_secs(3)))),
        worker: Arc::new(AtomicBool::new(false)),
        tray: Arc::new(AtomicBool::new(false)),
        instance: None,
    };
    for tick in 0..30 {
        assert!(!gate.due(now + std::time::Duration::from_millis(tick * 100)));
    }
    assert!(gate.due(now + std::time::Duration::from_secs(3)));
    *gate.deadline.lock().unwrap() = None;
    assert!(!gate.due(now));
    gate.worker.store(true, Ordering::Release);
    assert!(gate.due(now));
    gate.worker.store(false, Ordering::Release);
    gate.tray.store(true, Ordering::Release);
    assert!(gate.due(now));
}
