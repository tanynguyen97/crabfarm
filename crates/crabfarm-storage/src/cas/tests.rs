use super::*;

fn owner(n: u8) -> NodeId {
    NodeId([n; 16])
}

fn store(max: u64) -> (tempfile::TempDir, BlobStore) {
    let d = tempfile::tempdir().unwrap();
    let s = BlobStore::open(&d.path().join("cache"), max).unwrap();
    (d, s)
}

fn put(s: &BlobStore, o: NodeId, key: &[u8; 32], data: &[u8]) -> BlobHash {
    let h = BlobHash::of(data);
    s.put(o, key, &h, data).unwrap();
    h
}

/// CF-10: a blob a running job needs survives `remove` and `evict`.
#[test]
fn pinned_blobs_survive_remove_and_evict_until_released() {
    let (_d, s) = store(0);
    let key = [7u8; 32];
    let h = put(&s, owner(1), &key, b"input of a running job");
    let other = put(&s, owner(1), &key, b"unpinned");
    let pin = s.pin(owner(1), [h]);
    let nested = s.pin(owner(1), [h]);
    s.remove(owner(1), &h).unwrap();
    s.evict().unwrap();
    assert!(s.has(owner(1), &h), "pinned blob was deleted");
    assert!(
        !s.has(owner(1), &other),
        "evict must still free unpinned blobs"
    );
    drop(pin);
    assert!(s.has(owner(1), &h), "still held by the second pin");
    drop(nested);
    assert!(
        !s.has(owner(1), &h),
        "the requested removal happens when the last pin goes"
    );
    // Pinning also covers a blob that has not arrived yet; without a removal request it stays.
    let later = BlobHash::of(b"arrives later");
    let g = s.pin(owner(1), [later]);
    s.put(owner(1), &key, &later, b"arrives later").unwrap();
    s.evict().unwrap();
    assert!(s.has(owner(1), &later));
    drop(g);
    s.evict().unwrap();
    assert!(!s.has(owner(1), &later), "unpinned again, evicted");
}

#[test]
fn pin_acquired_after_eviction_scan_survives_deletion() {
    let (_dir, store) = store(0);
    let hash = put(&store, owner(1), &[7; 32], b"late pin");
    let mut pin = None;
    store
        .evict_before_delete(|| pin = Some(store.pin(owner(1), [hash])))
        .unwrap();
    assert!(store.has(owner(1), &hash));
    drop(pin);
    store.evict().unwrap();
    assert!(!store.has(owner(1), &hash));
}

#[test]
fn round_trip_and_layout() {
    let (_d, s) = store(u64::MAX);
    let key = [7u8; 32];
    let h = put(&s, owner(1), &key, b"hello blob");
    assert!(s.has(owner(1), &h));
    assert_eq!(s.get(owner(1), &key, &h).unwrap(), b"hello blob");
    let hex = h.to_hex();
    let p = s.dir.join(owner(1).to_hex()).join(&hex[..2]).join(&hex);
    let raw = fs::read(p).unwrap();
    assert_eq!(&raw[..4], b"CFB1");
    assert!(
        !raw.windows(10).any(|w| w == b"hello blob"),
        "stored plaintext"
    );
}

#[test]
fn put_rejects_wrong_hash() {
    let (_d, s) = store(u64::MAX);
    let h = BlobHash::of(b"a");
    assert!(s.put(owner(1), &[1; 32], &h, b"b").is_err());
    assert!(!s.has(owner(1), &h));
}

#[test]
fn wrong_key_fails() {
    let (_d, s) = store(u64::MAX);
    let h = put(&s, owner(1), &[1; 32], b"secret");
    assert!(s.get(owner(1), &[2; 32], &h).is_err());
}

#[test]
fn wrong_owner_fails() {
    let (_d, s) = store(u64::MAX);
    let h = put(&s, owner(1), &[1; 32], b"secret");
    assert!(!s.has(owner(2), &h));
    assert!(s.get(owner(2), &[1; 32], &h).is_err());
}

#[test]
fn tampered_file_fails() {
    let (_d, s) = store(u64::MAX);
    let key = [3u8; 32];
    let h = put(&s, owner(1), &key, b"some content here");
    let p = s.path_of(owner(1), &h);
    let mut raw = fs::read(&p).unwrap();
    let last = raw.len() - 1;
    raw[last] ^= 1;
    fs::write(&p, &raw).unwrap();
    assert!(s.get(owner(1), &key, &h).is_err());
}

#[test]
fn swapped_file_fails() {
    // A valid blob copied under another hash must not authenticate (AAD).
    let (_d, s) = store(u64::MAX);
    let key = [3u8; 32];
    let a = put(&s, owner(1), &key, b"aaa");
    let b = BlobHash::of(b"bbb");
    let dst = s.path_of(owner(1), &b);
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    fs::copy(s.path_of(owner(1), &a), &dst).unwrap();
    assert!(s.get(owner(1), &key, &b).is_err());
}

#[test]
fn remove_is_idempotent() {
    let (_d, s) = store(u64::MAX);
    let h = put(&s, owner(1), &[1; 32], b"x");
    s.remove(owner(1), &h).unwrap();
    s.remove(owner(1), &h).unwrap();
    assert!(!s.has(owner(1), &h));
}

#[test]
fn stale_blobs_are_evicted_even_under_size_limit() {
    let (_d, s) = store(u64::MAX);
    let key = [9u8; 32];
    let old = put(&s, owner(1), &key, b"old");
    let fresh = put(&s, owner(1), &key, b"fresh");
    fs::OpenOptions::new()
        .write(true)
        .open(s.path_of(owner(1), &old))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(4 * 86400))
        .unwrap();
    s.evict_to_with_age(u64::MAX, Some(Duration::from_secs(3 * 86400)))
        .unwrap();
    assert!(!s.has(owner(1), &old));
    assert!(s.has(owner(1), &fresh));
}

#[test]
fn age_cleanup_respects_refresh_pins_and_disabled_policy() {
    let (_d, s) = store(u64::MAX);
    let key = [8u8; 32];
    let pinned = put(&s, owner(1), &key, b"pinned");
    let refreshed = put(&s, owner(1), &key, b"refreshed");
    let old = SystemTime::now() - Duration::from_secs(4 * 86400);
    for hash in [&pinned, &refreshed] {
        fs::OpenOptions::new()
            .write(true)
            .open(s.path_of(owner(1), hash))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    s.evict_to_with_age(u64::MAX, None).unwrap();
    assert!(s.has(owner(1), &pinned));
    s.get(owner(1), &key, &refreshed).unwrap();
    let guard = s.pin(owner(1), [pinned]);
    s.evict_to_with_age(u64::MAX, Some(Duration::from_secs(3 * 86400)))
        .unwrap();
    assert!(s.has(owner(1), &pinned));
    assert!(s.has(owner(1), &refreshed));
    drop(guard);
    s.evict_to_with_age(u64::MAX, Some(Duration::from_secs(3 * 86400)))
        .unwrap();
    assert!(!s.has(owner(1), &pinned));
}

#[test]
fn evicts_oldest_first_and_get_refreshes() {
    let (_d, s) = store(u64::MAX);
    let key = [9u8; 32];
    let hashes: Vec<BlobHash> = (0..4u8)
        .map(|i| put(&s, owner(1), &key, &vec![i; 1000]))
        .collect();
    // Explicit mtimes: 0 oldest .. 3 newest, then use blob 0 so it becomes newest.
    let base = SystemTime::now() - Duration::from_secs(1000);
    for (i, h) in hashes.iter().enumerate() {
        let f = fs::OpenOptions::new()
            .write(true)
            .open(s.path_of(owner(1), h))
            .unwrap();
        f.set_modified(base + Duration::from_secs(i as u64 * 10))
            .unwrap();
    }
    s.get(owner(1), &key, &hashes[0]).unwrap();
    let one = fs::metadata(s.path_of(owner(1), &hashes[0])).unwrap().len();
    let small = BlobStore {
        dir: s.dir.clone(),
        max_bytes: one * 2,
        pins: Mutex::default(),
    };
    let freed = small.evict().unwrap();
    assert_eq!(freed, one * 2);
    assert!(!s.has(owner(1), &hashes[1]));
    assert!(!s.has(owner(1), &hashes[2]));
    assert!(s.has(owner(1), &hashes[0]));
    assert!(s.has(owner(1), &hashes[3]));
}

#[test]
fn chunk_round_trip_large() {
    let data: Vec<u8> = (0..(2 * CHUNK_SIZE + 12345))
        .map(|i| (i % 251) as u8 ^ (i / 7) as u8)
        .collect();
    let h = BlobHash::of(&data);
    let cs = chunks(&data);
    assert_eq!(cs.len(), 3);
    assert_eq!(cs[1].0, CHUNK_SIZE as u64);
    assert!(cs[2].1 && !cs[0].1 && !cs[1].1);
    let mut a = Assembler::default();
    let mut out = None;
    for (off, last, d) in &cs {
        out = a.push(&h, *off, *last, d).unwrap();
    }
    assert_eq!(out.unwrap(), data);
}

#[test]
fn empty_blob_round_trip() {
    let h = BlobHash::of(b"");
    let cs = chunks(b"");
    assert_eq!(cs.len(), 1);
    let mut a = Assembler::default();
    assert_eq!(
        a.push(&h, 0, true, &cs[0].2).unwrap().unwrap(),
        Vec::<u8>::new()
    );
}

#[test]
fn assembler_rejects_out_of_order() {
    let data = vec![5u8; CHUNK_SIZE + 10];
    let h = BlobHash::of(&data);
    let cs = chunks(&data);
    let mut a = Assembler::default();
    assert!(a.push(&h, cs[1].0, cs[1].1, &cs[1].2).is_err());
    let mut a = Assembler::default();
    a.push(&h, 0, false, &cs[0].2).unwrap();
    assert!(a.push(&h, 0, false, &cs[0].2).is_err(), "repeated offset");
}

#[test]
fn assembler_rejects_hash_mismatch_and_garbage() {
    let data = vec![1u8; 100];
    let cs = chunks(&data);
    let mut a = Assembler::default();
    assert!(a.push(&BlobHash::of(b"other"), 0, true, &cs[0].2).is_err());
    let mut a = Assembler::default();
    assert!(a.push(&BlobHash::of(&data), 0, true, b"not zstd").is_err());
}

#[test]
fn assembler_rejects_oversize_chunk_and_total() {
    let big = vec![0u8; CHUNK_SIZE + 1];
    let comp = zstd::bulk::compress(&big, 3).unwrap();
    let mut a = Assembler::default();
    assert!(
        a.push(&BlobHash::of(&big), 0, true, &comp).is_err(),
        "chunk above CHUNK_SIZE"
    );

    // Same guard as the 256 MiB cap, with a small limit so the test is cheap.
    let data = vec![3u8; 3 * CHUNK_SIZE];
    let h = BlobHash::of(&data);
    let comp = zstd::bulk::compress(&data[..CHUNK_SIZE], 3).unwrap();
    let mut a = Assembler::default();
    a.limit = 2 * CHUNK_SIZE as u64 + 10;
    assert!(a.push(&h, 0, false, &comp).unwrap().is_none());
    assert!(
        a.push(&h, CHUNK_SIZE as u64, false, &comp)
            .unwrap()
            .is_none()
    );
    assert!(
        a.push(&h, 2 * CHUNK_SIZE as u64, false, &comp).is_err(),
        "total above limit"
    );
}

#[test]
fn blob_limit_is_the_design_cap() {
    assert_eq!(MAX_BLOB_BYTES, 256 * 1024 * 1024);
}

#[test]
fn assembler_rejects_short_non_final_chunk() {
    let data = vec![4u8; 2 * CHUNK_SIZE];
    let h = BlobHash::of(&data);
    let short = zstd::bulk::compress(&data[..1000], 3).unwrap();
    let mut a = Assembler::default();
    assert!(
        a.push(&h, 0, false, &short).is_err(),
        "short chunk that is not the last"
    );
    // A short final chunk is normal.
    let tail = vec![4u8; 1000];
    let mut a = Assembler::default();
    assert!(
        a.push(&BlobHash::of(&tail), 0, true, &short)
            .unwrap()
            .is_some()
    );
}

#[test]
fn assembly_budget_caps_blobs_and_bytes_and_releases() {
    static BLOBS: AssemblyBudget = AssemblyBudget::new(2, u64::MAX);
    let chunk = |n: u8| {
        let d = vec![n; CHUNK_SIZE];
        (BlobHash::of(&d), zstd::bulk::compress(&d, 1).unwrap())
    };
    let (h1, c1) = chunk(1);
    let (h2, c2) = chunk(2);
    let (h3, c3) = chunk(3);
    let (mut a, mut b, mut c) = (
        Assembler::with_budget(&BLOBS),
        Assembler::with_budget(&BLOBS),
        Assembler::with_budget(&BLOBS),
    );
    a.push(&h1, 0, false, &c1).unwrap();
    b.push(&h2, 0, false, &c2).unwrap();
    assert!(
        c.push(&h3, 0, false, &c3).is_err(),
        "third concurrent blob refused"
    );
    assert_eq!(BLOBS.in_flight().0, 2);
    drop(a);
    assert!(c.push(&h3, 0, false, &c3).is_ok(), "slot freed by drop");
    drop((b, c));
    assert_eq!(BLOBS.in_flight(), (0, 0));

    // Bytes: room for one and a half chunks.
    static BYTES: AssemblyBudget =
        AssemblyBudget::new(10, CHUNK_SIZE as u64 + CHUNK_SIZE as u64 / 2);
    let (mut a, mut b) = (
        Assembler::with_budget(&BYTES),
        Assembler::with_budget(&BYTES),
    );
    a.push(&h1, 0, false, &c1).unwrap();
    assert!(
        b.push(&h2, 0, false, &c2).is_err(),
        "second chunk exceeds the byte budget"
    );
    // A finished blob returns its bytes and its slot.
    let small = vec![9u8; 10];
    let mut f = Assembler::with_budget(&BYTES);
    f.push(
        &BlobHash::of(&small),
        0,
        true,
        &zstd::bulk::compress(&small, 1).unwrap(),
    )
    .unwrap()
    .unwrap();
    drop((a, b, f));
    assert_eq!(BYTES.in_flight(), (0, 0));
}

#[test]
fn assembler_rejects_mixed_hashes_and_chunks_after_last() {
    let data = vec![2u8; CHUNK_SIZE + 1];
    let h = BlobHash::of(&data);
    let cs = chunks(&data);
    let mut a = Assembler::default();
    a.push(&h, 0, false, &cs[0].2).unwrap();
    assert!(
        a.push(&BlobHash::of(b"zz"), cs[1].0, true, &cs[1].2)
            .is_err()
    );
    let mut a = Assembler::default();
    a.push(&h, 0, false, &cs[0].2).unwrap();
    a.push(&h, cs[1].0, true, &cs[1].2).unwrap();
    assert!(a.push(&h, data.len() as u64, true, &cs[1].2).is_err());
}

#[test]
fn runtime_eviction_limit_can_shrink_and_grow_on_the_existing_store() {
    let (_dir, store) = store(u64::MAX);
    let hash = put(&store, owner(1), &[7; 32], b"pinned during limit change");
    let unused = put(&store, owner(1), &[7; 32], b"unused");
    let pin = store.pin(owner(1), [hash]);
    assert!(store.evict_to(0).unwrap() > 0);
    assert!(!store.has(owner(1), &unused));
    assert!(store.has(owner(1), &hash));
    drop(pin);
    assert_eq!(store.evict_to(u64::MAX).unwrap(), 0);
    assert!(store.has(owner(1), &hash));
    assert!(store.evict_to(0).unwrap() > 0);
    assert!(!store.has(owner(1), &hash));
}
