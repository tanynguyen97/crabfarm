use super::*;
#[test]
fn duplicate_requests_are_drained_before_owner_exits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("job");
    std::fs::create_dir(&path).unwrap();
    let mut cleanup = Cleanup::new().unwrap();
    for _ in 0..100 {
        cleanup.request(path.clone());
    }
    cleanup.finish();
    assert!(!path.exists());
    assert!(crate::node::lock(&cleanup.shared.0).paths.is_empty());
}
