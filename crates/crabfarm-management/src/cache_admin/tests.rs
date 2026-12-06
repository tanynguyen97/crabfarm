use super::*;

fn fixture() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let entries = home.path().join("ccache/entries/ab");
    let blobs = home.path().join("ccache/blobs/cc");
    std::fs::create_dir_all(&entries).unwrap();
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::write(entries.join("result"), b"encrypted index").unwrap();
    std::fs::write(blobs.join("output"), b"encrypted output").unwrap();
    (home, destination)
}

#[test]
fn migration_preserves_bytes_original_and_settings_across_reopen() {
    let (home, destination) = fixture();
    std::fs::write(
        home.path().join("config.toml"),
        "# preserved\ncache = true\n",
    )
    .unwrap();
    let usage = crate::ccache::disk_usage(home.path());
    change_location(home.path(), destination.path(), ChangeMode::Migrate).unwrap();
    assert_eq!(crate::ccache::disk_usage(home.path()), usage);
    assert_eq!(
        std::fs::read(destination.path().join("entries/ab/result")).unwrap(),
        b"encrypted index"
    );
    assert_eq!(
        std::fs::read(destination.path().join("blobs/cc/output")).unwrap(),
        b"encrypted output"
    );
    assert!(home.path().join("ccache/entries/ab/result").exists());
    assert_eq!(
        std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
        "# preserved\ncache = true\n"
    );
    crate::ccache::clear(home.path()).unwrap();
    assert!(home.path().join("ccache/entries/ab/result").exists());
}

#[test]
fn start_empty_leaves_original_results_and_uses_new_store() {
    let (home, destination) = fixture();
    change_location(home.path(), destination.path(), ChangeMode::Empty).unwrap();
    assert_eq!(crate::ccache::disk_usage(home.path()), Default::default());
    assert!(home.path().join("ccache/entries/ab/result").exists());
    crate::ccache::Ccache::open(home.path(), &[7; 32], 1).unwrap();
    assert!(destination.path().join("entries").is_dir());
}

#[test]
fn held_node_lock_nonempty_destination_and_overlaps_preserve_active_cache() {
    let (home, destination) = fixture();
    let lock = crate::node::NodeLock::acquire(home.path()).unwrap();
    assert!(change_location(home.path(), destination.path(), ChangeMode::Migrate).is_err());
    drop(lock);
    std::fs::write(destination.path().join("keep"), b"unrelated").unwrap();
    for target in [
        destination.path().to_path_buf(),
        home.path().join("ccache/nested"),
        home.path().to_path_buf(),
        home.path().join("jobs/new-cache"),
        PathBuf::from("relative"),
    ] {
        assert!(change_location(home.path(), &target, ChangeMode::Migrate).is_err());
    }
    assert!(!home.path().join(crate::ccache::LOCATION_FILE).exists());
    assert!(!home.path().join("ccache/nested").exists());
    assert!(home.path().join("ccache/entries/ab/result").exists());
    assert_eq!(
        std::fs::read(destination.path().join("keep")).unwrap(),
        b"unrelated"
    );
}

#[test]
fn copy_failure_leaves_original_location_and_empty_destination() {
    let (home, destination) = fixture();
    std::fs::write(home.path().join("ccache/unexpected"), b"unrelated").unwrap();
    assert!(change_location(home.path(), destination.path(), ChangeMode::Migrate).is_err());
    assert!(!home.path().join(crate::ccache::LOCATION_FILE).exists());
    assert!(
        std::fs::read_dir(destination.path())
            .unwrap()
            .next()
            .is_none()
    );
    assert!(home.path().join("ccache/entries/ab/result").exists());
}

#[test]
fn a_new_destination_and_second_relocation_use_the_saved_source() {
    let (home, destination) = fixture();
    let first = destination.path().join("new/first");
    let second = destination.path().join("second");
    change_location(home.path(), &first, ChangeMode::Migrate).unwrap();
    std::fs::write(first.join("entries/ab/new-result"), b"new cached result").unwrap();
    change_location(home.path(), &second, ChangeMode::Migrate).unwrap();
    assert_eq!(
        std::fs::read(second.join("entries/ab/new-result")).unwrap(),
        b"new cached result"
    );
    assert!(first.join("entries/ab/new-result").exists());
}

#[test]
fn migrated_encrypted_result_can_be_loaded_by_the_reopened_cache() {
    use crate::ccache::{CACHE_FORMAT, CacheKey, Ccache, Entry, EntryOutput};
    use crate::proto::{BlobHash, ClientPath, PathStyle};
    let home = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let cache = Ccache::open(home.path(), &[7; 32], 1).unwrap();
    let key = CacheKey([4; 32]);
    let bytes = b"compiled artifact";
    let hash = BlobHash::of(bytes);
    cache.put_blob(&hash, bytes).unwrap();
    let entry = Entry {
        format: CACHE_FORMAT,
        key: key.0,
        crate_name: "fixture".into(),
        created: 1,
        cache_paths: Vec::new(),
        outputs: vec![EntryOutput {
            path: ClientPath::parse(PathStyle::Posix, "/target/artifact.rlib").unwrap(),
            hash,
            size: bytes.len() as u64,
        }],
        lines: vec![],
    };
    cache.store(&key, &entry).unwrap();
    drop(cache);
    change_location(home.path(), destination.path(), ChangeMode::Migrate).unwrap();
    let cache = Ccache::open(home.path(), &[7; 32], 1).unwrap();
    assert_eq!(cache.lookup(&key), Some(entry.clone()));
    assert_eq!(cache.load(&entry).unwrap(), vec![bytes.to_vec()]);
}

#[test]
fn setting_write_failure_keeps_original_active_and_verified_destination() {
    let (home, destination) = fixture();
    std::fs::create_dir(
        home.path()
            .join(crate::ccache::LOCATION_FILE)
            .with_extension("tmp"),
    )
    .unwrap();
    assert!(change_location(home.path(), destination.path(), ChangeMode::Migrate).is_err());
    assert!(!home.path().join(crate::ccache::LOCATION_FILE).exists());
    assert!(home.path().join("ccache/entries/ab/result").exists());
    assert_eq!(
        std::fs::read(destination.path().join("entries/ab/result")).unwrap(),
        b"encrypted index"
    );
}
