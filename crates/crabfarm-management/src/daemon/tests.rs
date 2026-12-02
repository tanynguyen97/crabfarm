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
