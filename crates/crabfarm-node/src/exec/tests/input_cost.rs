//! Bounded, opt-in stage investigation, not a benchmark or a transport model.
use crate::cas::BlobStore;
use crate::inputs::{HashCache, collect};
use crate::proto::{BlobHash, ClientPath, NodeId};
use std::fs::{self, File, FileTimes};
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

const OWNER: NodeId = NodeId([17; 16]);
const KEY: [u8; 32] = [23; 32];

fn stamp(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
        .unwrap();
}

#[test]
#[ignore = "bounded input-cost investigation; run explicitly with --ignored --nocapture"]
fn bounded_input_preparation_and_materialization_probe() {
    let tmp = tempfile::tempdir().unwrap();
    let package = tmp.path().join("package");
    let generated = tmp.path().join("generated");
    let dependency = tmp.path().join("dependency.rlib");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::create_dir(&generated).unwrap();
    for n in 0..32 {
        fs::write(package.join(format!("src/input{n}.rs")), vec![b'a'; 1024]).unwrap();
    }
    for n in 0..4 {
        fs::write(
            package.join(format!("data{n}.bin")),
            vec![n as u8; 256 * 1024],
        )
        .unwrap();
    }
    let generated_file = generated.join("generated.rs");
    fs::write(&generated_file, b"pub const VALUE: u8 = 1;").unwrap();
    // This is a known dependency stand-in, not a depgraph validation fixture.
    fs::write(&dependency, vec![b'd'; 64 * 1024]).unwrap();
    let files = || {
        let mut collected = collect(&package, Some(&generated), &[], &[], cfg!(windows)).unwrap();
        collected.files.push((dependency.clone(), 64 * 1024, false));
        collected
    };
    for (path, _, _) in files().files {
        stamp(&path, 1_700_000_000);
    }
    let store = BlobStore::open(&tmp.path().join("encrypted"), u64::MAX).unwrap();
    let mut cache = HashCache::default();
    let mut original = Vec::new();
    for pass in 0..3 {
        let started = Instant::now();
        let collected = files();
        let scan = started.elapsed();
        assert_eq!(collected.files.len(), 38);
        let started = Instant::now();
        let manifest: Vec<_> = collected
            .files
            .iter()
            .map(|(path, _, _)| {
                let client = ClientPath::from_local(path, Path::new(".")).unwrap();
                let (hash, size) = cache.hash(&client, path).unwrap();
                (client, hash, size)
            })
            .collect();
        let hash_time = started.elapsed();
        assert_eq!(cache.entries.len(), 38);
        if pass == 0 {
            original = manifest.clone();
        } else {
            assert_eq!(manifest, original);
        }
        let started = Instant::now();
        let mut missing = std::collections::HashSet::new();
        for (_, hash, _) in &manifest {
            if !store.has(OWNER, hash) {
                missing.insert(*hash);
            }
        }
        let have_need = started.elapsed();
        assert_eq!(missing.len(), if pass == 0 { 7 } else { 0 });
        let started = Instant::now();
        for (client, hash, _) in &manifest {
            if missing.remove(hash) {
                store
                    .put(OWNER, &KEY, hash, &fs::read(client.to_local()).unwrap())
                    .unwrap();
            }
        }
        let store_time = started.elapsed();
        let sandbox = tmp.path().join(format!("sandbox{pass}"));
        let map = crate::paths::SandboxMap::new(sandbox.clone());
        let mut decrypt = Duration::ZERO;
        let mut write = Duration::ZERO;
        for (client, hash, size) in &manifest {
            let started = Instant::now();
            let data = store.get(OWNER, &KEY, hash).unwrap();
            decrypt += started.elapsed();
            assert_eq!(data.len() as u64, *size);
            assert_eq!(BlobHash::of(&data), *hash);
            let started = Instant::now();
            let dst = map.to_sandbox(client).unwrap();
            fs::create_dir_all(dst.parent().unwrap()).unwrap();
            fs::write(&dst, &data).unwrap();
            write += started.elapsed();
            assert_eq!(
                fs::read(&dst).unwrap(),
                fs::read(client.to_local()).unwrap()
            );
            // Mutating one job's file must not mutate the retained encrypted blob.
            fs::write(&dst, b"job-local mutation").unwrap();
            assert_eq!(store.get(OWNER, &KEY, hash).unwrap(), data);
        }
        let started = Instant::now();
        fs::remove_dir_all(&sandbox).unwrap();
        let cleanup = started.elapsed();
        assert!(!sandbox.exists());
        eprintln!(
            "input-cost pass={pass} files=38 bytes={} unique=7 scan_us={} hash_us={} have_need_us={} store_us={} decrypt_us={} write_us={} cleanup_us={}",
            manifest.iter().map(|(_, _, size)| size).sum::<u64>(),
            scan.as_micros(),
            hash_time.as_micros(),
            have_need.as_micros(),
            store_time.as_micros(),
            decrypt.as_micros(),
            write.as_micros(),
            cleanup.as_micros()
        );
    }
    // New reads cannot be inferred from historical dep-info: enumerate again.
    fs::write(package.join("src/new.rs"), b"pub const NEW: u8 = 2;").unwrap();
    assert_eq!(files().files.len(), 39);
    // Same-size source, generated and dependency edits must invalidate warm hashes.
    for path in [package.join("src/input0.rs"), generated_file, dependency] {
        let client = ClientPath::from_local(&path, Path::new(".")).unwrap();
        let old = cache.hash(&client, &path).unwrap();
        let mut data = fs::read(&path).unwrap();
        data[0] ^= 1;
        fs::write(&path, &data).unwrap();
        stamp(&path, 1_700_000_001);
        let new = cache.hash(&client, &path).unwrap();
        assert_eq!(new.1, old.1);
        assert_ne!(new.0, old.0);
        assert_eq!(new.0, BlobHash::of(&data));
    }
    let hash = original[0].1;
    assert!(store.get(OWNER, &[0; 32], &hash).is_err());
    assert!(store.get(NodeId([18; 16]), &KEY, &hash).is_err());
}
