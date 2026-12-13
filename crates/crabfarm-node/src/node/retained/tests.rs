use super::*;

#[test]
fn prune_skips_active_and_evicts_expired_and_over_budget_trees() {
    let home = tempfile::tempdir().unwrap();
    let base = store(home.path());
    let leases = Leases::default();
    let tree = |index| {
        let path = workspace(
            home.path(),
            NodeId([index; 16]),
            BlobHash([1; 32]),
            BlobHash([2; 32]),
        );
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("last-use"), []).unwrap();
        fs::write(path.join("artifact"), [0; 128]).unwrap();
        path
    };
    let active = tree(1);
    let _guard = leases.get(&active).try_lock_owned().unwrap();
    let expired = tree(2);
    fs::File::options()
        .write(true)
        .open(expired.join("last-use"))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(4 * 86400))
        .unwrap();
    let fresh = tree(3);
    leases.prune(&base, 1 << 20).unwrap();
    assert!(!expired.exists() && fresh.exists() && active.exists());
    leases.prune(&base, 100).unwrap();
    assert!(!fresh.exists() && active.exists());
    drop(_guard);
    leases.prune(&base, 0).unwrap();
    assert!(!active.exists());
}

#[test]
fn manifest_bounds_charge_multiple_paths_to_the_same_blob() {
    let hash = BlobHash([1; 32]);
    let files = (0..9)
        .map(|i| (format!("src/{i}"), hash, REMOTE_BUILD_MAX_FILE as u32))
        .collect();
    assert!(sizes(&files).is_err());
    assert!(sizes(&vec![("src/a".into(), hash, 1), ("src/A".into(), hash, 1)]).is_err());
}
