use super::*;
use crate::proto::{JobId, ToolchainId};

fn cp(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Windows, s).unwrap()
}

fn input(path: &str, content: &[u8]) -> InputFile {
    InputFile {
        path: cp(path),
        hash: BlobHash::of(content),
        size: content.len() as u64,
        executable: false,
    }
}

type Edit = Box<dyn Fn(&mut JobSpec)>;

fn spec() -> JobSpec {
    JobSpec {
        job_id: JobId([1; 16]),
        toolchain: ToolchainId {
            release: "1.100.0".into(),
            commit_hash: "a".repeat(40),
            commit_date: "2026-11-10".into(),
            host: "x86_64-pc-windows-msvc".into(),
        },
        target: "x86_64-pc-windows-msvc".into(),
        args: vec![
            Arg::Plain("--crate-name".into()),
            Arg::Plain("foo".into()),
            Arg::Path(cp(r"C:\p\src\lib.rs")),
            Arg::PrefixedPath {
                prefix: "--out-dir=".into(),
                path: cp(r"C:\p\target\debug\deps"),
            },
            Arg::Plain("-C".into()),
            Arg::Plain("opt-level=0".into()),
        ],
        cwd: cp(r"C:\p"),
        env: vec![
            ("CARGO_PKG_NAME".into(), EnvValue::Plain("foo".into())),
            ("CARGO_MANIFEST_DIR".into(), EnvValue::Path(cp(r"C:\p"))),
        ],
        extra_env: vec![],
        build_env: vec![],
        inputs: vec![
            input(r"C:\p\src\lib.rs", b"fn a() {}"),
            input(r"C:\p\src\b.rs", b"fn b() {}"),
        ],
        dirs: vec![],
        out_dir: cp(r"C:\p\target\debug\deps"),
        crate_name: "foo".into(),
        no_retain: false,
        needs_host: false,
        cache_paths: Vec::new(),
        shared_cache: false,
        link_profile: None,
    }
}

/// Every component of the key matters (CF-28): changing any one of them
/// gives another key, and things that must not matter do not.
#[test]
fn the_key_changes_with_every_component_and_only_with_them() {
    let base = cache_key(&spec());
    assert_eq!(base, cache_key(&spec()), "stable");
    let changed: Vec<(&str, Edit)> = vec![
        (
            "release",
            Box::new(|s| s.toolchain.release = "1.101.0".into()),
        ),
        (
            "commit",
            Box::new(|s| s.toolchain.commit_hash = "b".repeat(40)),
        ),
        (
            "host",
            Box::new(|s| s.toolchain.host = "aarch64-apple-darwin".into()),
        ),
        (
            "target",
            Box::new(|s| s.target = "x86_64-unknown-linux-gnu".into()),
        ),
        ("cwd", Box::new(|s| s.cwd = cp(r"C:\q"))),
        (
            "arg value",
            Box::new(|s| s.args[5] = Arg::Plain("opt-level=3".into())),
        ),
        (
            "extra arg",
            Box::new(|s| s.args.push(Arg::Plain("--cfg=x".into()))),
        ),
        (
            "arg path (client path)",
            Box::new(|s| {
                s.args[3] = Arg::PrefixedPath {
                    prefix: "--out-dir=".into(),
                    path: cp(r"C:\other\deps"),
                }
            }),
        ),
        (
            "arg kind",
            Box::new(|s| s.args[1] = Arg::Path(cp(r"C:\foo"))),
        ),
        (
            "env value",
            Box::new(|s| s.env[0].1 = EnvValue::Plain("bar".into())),
        ),
        (
            "env name",
            Box::new(|s| s.env[0].0 = "CARGO_PKG_VERSION".into()),
        ),
        (
            "env added",
            Box::new(|s| s.env.push(("X".into(), EnvValue::Plain("1".into())))),
        ),
        (
            "env path",
            Box::new(|s| s.env[1].1 = EnvValue::Path(cp(r"C:\other"))),
        ),
        (
            "Apple deployment target (rustc bakes it into the objects)",
            Box::new(|s| {
                s.env.push((
                    "MACOSX_DEPLOYMENT_TARGET".into(),
                    EnvValue::Plain("11.0".into()),
                ))
            }),
        ),
        (
            "input content",
            Box::new(|s| s.inputs[0] = input(r"C:\p\src\lib.rs", b"fn a() { }")),
        ),
        (
            "input path",
            Box::new(|s| s.inputs[1] = input(r"C:\p\src\c.rs", b"fn b() {}")),
        ),
        (
            "input added",
            Box::new(|s| s.inputs.push(input(r"C:\p\x.txt", b"x"))),
        ),
        (
            "input removed",
            Box::new(|s| {
                s.inputs.pop();
            }),
        ),
        (
            "input exec bit",
            Box::new(|s| s.inputs[0].executable = true),
        ),
    ];
    for (what, f) in &changed {
        let mut s = spec();
        f(&mut s);
        assert_ne!(cache_key(&s), base, "{what} must change the key");
    }
    // Not part of the key.
    let same: Vec<Edit> = vec![
        Box::new(|s| s.job_id = JobId([9; 16])),
        Box::new(|s| s.no_retain = true),
        Box::new(|s| s.needs_host = true),
        Box::new(|s| s.dirs.push(cp(r"C:\d"))),
        // The order inputs and variables were collected in.
        Box::new(|s| s.inputs.reverse()),
        Box::new(|s| s.env.reverse()),
    ];
    for f in same {
        let mut s = spec();
        f(&mut s);
        assert_eq!(cache_key(&s), base);
    }
}

#[test]
fn fields_cannot_run_into_each_other() {
    // ["ab", "c"] and ["a", "bc"] must not collide.
    let mut a = spec();
    a.args = vec![Arg::Plain("ab".into()), Arg::Plain("c".into())];
    let mut b = spec();
    b.args = vec![Arg::Plain("a".into()), Arg::Plain("bc".into())];
    assert_ne!(cache_key(&a), cache_key(&b));
}

const DEP: &str = "C:\\p\\target\\debug\\deps\\foo-1.rmeta: src\\lib.rs src\\b.rs\n\nsrc\\lib.rs:\nsrc\\b.rs:\n\n# env-dep:FOO=1\n";

#[test]
fn dep_info_files_are_listed_and_checked_against_the_inputs() {
    assert_eq!(dep_files(DEP), vec![r"src\lib.rs", r"src\b.rs"]);
    let s = spec();
    assert!(deps_covered(DEP, &s.cwd, &s.inputs));
    // Absolute spellings and another case on Windows are the same file.
    let abs = "x.rmeta: C:\\p\\SRC\\lib.rs\n\nC:\\p\\SRC\\lib.rs:\n";
    assert!(deps_covered(abs, &s.cwd, &s.inputs));
    // A file outside the inputs (include_str! from elsewhere) is not covered.
    let outside = "x.rmeta: src\\lib.rs ..\\shared.txt\n\nsrc\\lib.rs:\n..\\shared.txt:\n";
    assert!(!deps_covered(outside, &s.cwd, &s.inputs));
    // Nothing listed, or no dep-info at all, is not covered either.
    assert!(!deps_covered("x.rmeta:\n", &s.cwd, &s.inputs));
    assert!(!deps_covered("", &s.cwd, &s.inputs));
    // Escaped spaces.
    assert_eq!(dep_files("a: b\n\nmy\\ file.rs:\n"), vec!["my file.rs"]);
}

#[test]
fn an_entry_needs_complete_covered_output() {
    let s = spec();
    let k = cache_key(&s);
    let out = |n: &str| EntryOutput {
        path: cp(&format!(r"C:\p\target\debug\deps\{n}")),
        hash: BlobHash::of(n.as_bytes()),
        size: n.len() as u64,
    };
    let cap = |dep: Option<&str>, outputs: Vec<EntryOutput>| Captured {
        outputs,
        lines: vec![(false, "warning".into())],
        dep_info: dep.map(String::from),
    };
    assert!(entry_from(&s, &k, cap(Some(DEP), vec![out("foo-1.rlib")]), 1).is_some());
    assert!(entry_from(&s, &k, cap(None, vec![out("foo-1.rlib")]), 1).is_none());
    assert!(entry_from(&s, &k, cap(Some(DEP), vec![]), 1).is_none());
    let outside = "x: ..\\o.rs\n\n..\\o.rs:\n";
    assert!(entry_from(&s, &k, cap(Some(outside), vec![out("a")]), 1).is_none());
    let mut file_target = spec();
    file_target.target = r"C:\specs\mine.json".into();
    assert!(entry_from(&file_target, &k, cap(Some(DEP), vec![out("a")]), 1).is_none());
}

fn store(dir: &Path) -> Ccache {
    Ccache::open(dir, &[7; 32], 1).unwrap()
}

fn put(c: &Ccache, s: &JobSpec, files: &[(&str, &[u8])]) -> (CacheKey, Entry) {
    let k = cache_key(s);
    let mut outputs = Vec::new();
    for (n, data) in files {
        let h = BlobHash::of(data);
        c.put_blob(&h, data).unwrap();
        outputs.push(EntryOutput {
            path: cp(&format!(r"C:\p\target\debug\deps\{n}")),
            hash: h,
            size: data.len() as u64,
        });
    }
    let e = entry_from(
        s,
        &k,
        Captured {
            outputs,
            lines: vec![(false, "{\"artifact\":\"x\",\"emit\":\"metadata\"}".into())],
            dep_info: Some(DEP.into()),
        },
        5,
    )
    .unwrap();
    c.store(&k, &e).unwrap();
    (k, e)
}

#[test]
fn age_cleanup_expires_old_indices_and_keeps_refreshed_results() {
    let d = tempfile::tempdir().unwrap();
    let c = store(d.path());
    let (old, _) = put(&c, &spec(), &[("foo-1.rlib", b"old")]);
    let mut other = spec();
    other.target = "x86_64-unknown-linux-gnu".into();
    let (fresh, entry) = put(&c, &other, &[("bar-1.rlib", b"fresh")]);
    let old_time = SystemTime::now() - std::time::Duration::from_secs(4 * 86400);
    for key in [&old, &fresh] {
        std::fs::OpenOptions::new()
            .write(true)
            .open(c.entry_path(key))
            .unwrap()
            .set_modified(old_time)
            .unwrap();
    }
    assert_eq!(c.lookup(&fresh), Some(entry));
    c.evict_to_with_age(u64::MAX, Some(std::time::Duration::from_secs(3 * 86400)))
        .unwrap();
    assert!(!c.entry_path(&old).exists());
    assert!(c.entry_path(&fresh).exists());
}

#[test]
fn an_entry_round_trips_and_is_found_only_with_the_right_key_and_secret() {
    let d = tempfile::tempdir().unwrap();
    let c = store(d.path());
    let s = spec();
    let (k, e) = put(
        &c,
        &s,
        &[("foo-1.rlib", b"rlib-bytes"), ("foo-1.d", b"dep")],
    );
    assert_eq!(c.lookup(&k).unwrap(), e);
    assert_eq!(
        c.load(&e).unwrap(),
        vec![b"rlib-bytes".to_vec(), b"dep".to_vec()]
    );
    // Another key: no entry.
    let mut other = spec();
    other.target = "x86_64-unknown-linux-gnu".into();
    assert!(c.lookup(&cache_key(&other)).is_none());
    // A node of another farm (another secret) cannot read the entry.
    let foreign = Ccache::open(d.path(), &[8; 32], 1).unwrap();
    assert!(foreign.lookup(&k).is_none());
    assert!(
        !foreign.entry_path(&k).exists(),
        "an unreadable entry is dropped"
    );
}

#[test]
fn a_tampered_blob_or_entry_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let c = store(d.path());
    let (k, e) = put(&c, &spec(), &[("foo-1.rlib", b"rlib-bytes")]);
    // Flip a byte of the blob on disk.
    let blob = walkdir::WalkDir::new(root_dir(d.path()).join("blobs"))
        .into_iter()
        .filter_map(|x| x.ok())
        .find(|x| x.file_type().is_file())
        .unwrap()
        .into_path();
    let mut raw = std::fs::read(&blob).unwrap();
    let n = raw.len();
    raw[n - 1] ^= 1;
    std::fs::write(&blob, raw).unwrap();
    assert!(c.load(&e).is_err(), "tampered blob must not load");
    // Flip a byte of the entry: it is not found (and removed).
    let (k2, _) = put(
        &c,
        &{
            let mut s = spec();
            s.crate_name = "bar".into();
            s
        },
        &[("bar-1.rlib", b"zzz")],
    );
    let p = c.entry_path(&k2);
    let mut raw = std::fs::read(&p).unwrap();
    let n = raw.len();
    raw[n - 1] ^= 1;
    std::fs::write(&p, raw).unwrap();
    assert!(c.lookup(&k2).is_none());
    // A missing blob makes the entry unusable too.
    std::fs::remove_file(&blob).unwrap();
    assert!(c.lookup(&k).is_none());
}

#[test]
fn disk_usage_counts_and_clear_removes() {
    let d = tempfile::tempdir().unwrap();
    let c = store(d.path());
    put(&c, &spec(), &[("foo-1.rlib", b"abc")]);
    let u = disk_usage(d.path());
    assert_eq!((u.entries, u.blobs), (1, 1));
    assert!(u.bytes > 0);
    assert_eq!(clear(d.path()).unwrap().entries, 1);
    assert_eq!(disk_usage(d.path()), DiskUsage::default());
}

#[test]
fn local_outputs_are_the_files_of_this_unit_only() {
    let d = tempfile::tempdir().unwrap();
    let deps = d.path().join("deps");
    std::fs::create_dir_all(&deps).unwrap();
    for n in [
        "libfoo-aa.rlib",
        "libfoo-aa.rmeta",
        "foo-aa.d",
        "libfoo-bb.rlib",
        "foo-bb.d",
        "libfoobar-aa.rlib",
        "other.txt",
        // Never part of an entry (CF-30).
        "foo-aa.pdb",
        "foo-aa.dll.lib",
        "foo-aa.dll.exp",
        "foo-aa.exp",
    ] {
        std::fs::write(deps.join(n), n).unwrap();
    }
    let mut s = spec();
    s.out_dir = ClientPath::from_local(&deps, Path::new(".")).unwrap();
    let produces =
        vec![ClientPath::from_local(&deps.join("libfoo-aa.rlib"), Path::new(".")).unwrap()];
    let before = SystemTime::now() - std::time::Duration::from_secs(60);
    let got = local_output_files(&s, &produces, "-aa", before).unwrap();
    let names: Vec<String> = got
        .iter()
        .map(|p| p.path.rsplit(['\\', '/']).next().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        vec!["foo-aa.d", "libfoo-aa.rlib", "libfoo-aa.rmeta"],
        "no .pdb, .dll.lib or .exp"
    );
    // Without the hash suffix the unit cannot be told apart.
    assert!(local_output_files(&s, &produces, "", before).is_none());
    // A missing announced product, or a missing dep-info, is not cacheable.
    std::fs::remove_file(deps.join("libfoo-aa.rlib")).unwrap();
    assert!(local_output_files(&s, &produces, "-aa", before).is_none());
    assert!(local_output_files(&s, &[], "-cc", before).is_none());
}

/// CF-30 P3: a file of this unit that an EARLIER run left (it was not
/// written during this run) is not an output of this run.
#[test]
fn local_outputs_exclude_what_an_earlier_run_left() {
    let d = tempfile::tempdir().unwrap();
    let deps = d.path().join("deps");
    std::fs::create_dir_all(&deps).unwrap();
    for n in ["libfoo-aa.rlib", "libfoo-aa.rmeta", "foo-aa.d"] {
        std::fs::write(deps.join(n), n).unwrap();
    }
    // The rmeta is a day old: a leftover of an earlier invocation.
    let old = SystemTime::now() - std::time::Duration::from_secs(86_400);
    std::fs::OpenOptions::new()
        .write(true)
        .open(deps.join("libfoo-aa.rmeta"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let mut s = spec();
    s.out_dir = ClientPath::from_local(&deps, Path::new(".")).unwrap();
    let produces =
        vec![ClientPath::from_local(&deps.join("libfoo-aa.rlib"), Path::new(".")).unwrap()];
    let started = SystemTime::now() - std::time::Duration::from_secs(5);
    let got = local_output_files(&s, &produces, "-aa", started).unwrap();
    let names: Vec<&str> = got
        .iter()
        .map(|p| p.path.rsplit(['\\', '/']).next().unwrap())
        .collect();
    assert_eq!(names, vec!["foo-aa.d", "libfoo-aa.rlib"]);
}

/// CF-30 P3: an entry with a file a replay could not carry is refused.
#[test]
fn an_entry_with_an_unreplayable_file_is_refused() {
    let s = spec();
    let k = cache_key(&s);
    let out = |size: u64| Captured {
        outputs: vec![EntryOutput {
            path: cp(r"C:\p\target\debug\deps\libfoo-1.rlib"),
            hash: BlobHash::of(b"x"),
            size,
        }],
        lines: vec![],
        dep_info: Some(DEP.into()),
    };
    assert!(entry_from(&s, &k, out(MAX_ENTRY_FILE_BYTES), 1).is_some());
    assert!(entry_from(&s, &k, out(MAX_ENTRY_FILE_BYTES + 1), 1).is_none());
    const { assert!(MAX_ENTRY_FILE_BYTES <= crate::cas::MAX_BLOB_BYTES) };
}

/// R7: a file over the limit is refused by its size, an exact fit is read.
#[test]
fn read_capped_refuses_by_size() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("out.rlib");
    std::fs::write(&f, b"0123456789").unwrap();
    assert_eq!(read_capped(&f, 10).as_deref(), Some(&b"0123456789"[..]));
    assert_eq!(read_capped(&f, 9), None, "one byte over");
    assert_eq!(read_capped(&f, 0), None);
    assert_eq!(read_capped(&d.path().join("missing"), 10), None);
    assert_eq!(read_capped(d.path(), 10), None, "a directory is no output");
}

/// R6: the wrapper refused a replay; that entry is deleted, others stay.
#[test]
fn remove_deletes_one_entry_only() {
    let d = tempfile::tempdir().unwrap();
    let c = store(d.path());
    let (k1, _) = put(&c, &spec(), &[("foo-1.rlib", b"one")]);
    let mut s2 = spec();
    s2.crate_name = "bar".into();
    s2.args.push(Arg::Plain("--cfg=bar".into()));
    let (k2, _) = put(&c, &s2, &[("bar-1.rlib", b"two")]);
    assert!(c.remove(&k1));
    assert!(c.lookup(&k1).is_none(), "removed");
    assert!(c.lookup(&k2).is_some(), "another entry stays");
    assert!(!c.remove(&k1), "nothing left to remove");
}

/// CF-30 P3: deleting a broken entry must not delete one that a
/// concurrent `store` wrote in its place.
#[test]
fn removing_a_broken_entry_spares_a_fresh_one() {
    let d = tempfile::tempdir().unwrap();
    let c = store(d.path());
    let (k, e) = put(&c, &spec(), &[("foo-1.rlib", b"one")]);
    let path = c.entry_path(&k);
    let stale = b"broken bytes judged earlier".to_vec();
    // The file holds a good entry now: it is not the file that was judged.
    remove_if_unchanged(&path, &stale);
    assert_eq!(c.lookup(&k).as_ref(), Some(&e), "the fresh entry survived");
    // The very bytes that were judged are removed.
    let raw = std::fs::read(&path).unwrap();
    remove_if_unchanged(&path, &raw);
    assert!(!path.exists());
    // `forget` only removes the entry it was given.
    let (k, e) = put(&c, &spec(), &[("foo-1.rlib", b"one")]);
    let mut other = e.clone();
    other.crate_name = "other".into();
    c.forget(&k, &other);
    assert!(c.lookup(&k).is_some(), "a different entry is not forgotten");
    c.forget(&k, &e);
    assert!(c.lookup(&k).is_none());
}

#[test]
fn relocated_cache_is_used_for_open_usage_and_clear() {
    let home = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let cache = store(home.path());
    let (key, entry) = put(&cache, &spec(), &[("foo.rlib", b"cached output")]);
    drop(cache);
    let target = destination.path().join("results");
    std::fs::rename(home.path().join("ccache"), &target).unwrap();
    std::fs::write(home.path().join("cache-location"), target.to_str().unwrap()).unwrap();
    assert_eq!(root_dir(home.path()), target);
    let cache = store(home.path());
    assert_eq!(cache.lookup(&key), Some(entry.clone()));
    assert_eq!(cache.load(&entry).unwrap(), vec![b"cached output".to_vec()]);
    assert_eq!(disk_usage(home.path()).entries, 1);
    clear(home.path()).unwrap();
    assert_eq!(disk_usage(home.path()), DiskUsage::default());
    assert!(!home.path().join("ccache").exists());
}

#[test]
fn invalid_cache_location_refuses_open_and_clear() {
    let home = tempfile::tempdir().unwrap();
    let cache = store(home.path());
    put(&cache, &spec(), &[("foo.rlib", b"cached output")]);
    drop(cache);
    std::fs::write(home.path().join("cache-location"), "relative/path").unwrap();
    assert!(Ccache::open(home.path(), &[7; 32], 1).is_err());
    assert!(clear(home.path()).is_err());
    assert!(home.path().join("ccache/entries").exists());
}

#[test]
fn shared_key_normalizes_only_declared_roles_and_preserves_flags_and_content() {
    let mut first = spec();
    first.cache_paths = vec![(cp(r"C:\p"), cp(r"C:\__crabfarm_v1\cwd"))];
    first.shared_cache = true;
    let mut second = first.clone();
    second.cwd = cp(r"C:\q");
    second.cache_paths[0].0 = cp(r"C:\q");
    second.out_dir = cp(r"C:\q\target\debug\deps");
    for arg in &mut second.args {
        match arg {
            Arg::Path(p) | Arg::PrefixedPath { path: p, .. } => {
                p.path = p.path.replace(r"C:\p", r"C:\q")
            }
            _ => {}
        }
    }
    for (_, value) in &mut second.env {
        if let EnvValue::Path(p) = value {
            p.path = p.path.replace(r"C:\p", r"C:\q");
        }
    }
    for input in &mut second.inputs {
        input.path.path = input.path.path.replace(r"C:\p", r"C:\q");
    }
    assert_eq!(cache_key(&first), cache_key(&second));
    second.args.push(Arg::Plain("--cfg=other".into()));
    assert_ne!(cache_key(&first), cache_key(&second));
    second.args.pop();
    second.inputs[0].hash = BlobHash::of(b"changed");
    assert_ne!(cache_key(&first), cache_key(&second));
    second.inputs = first.inputs.clone();
    first.shared_cache = false;
    second.shared_cache = false;
    assert_ne!(cache_key(&first), cache_key(&second));
}

#[test]
fn shared_entries_decline_reads_of_environment_values_with_variable_paths() {
    let mut job = spec();
    job.shared_cache = true;
    job.cache_paths = vec![(cp(r"C:\p"), cp(r"C:\__crabfarm_v1\cwd"))];
    let capture = || Captured {
        outputs: vec![EntryOutput {
            path: cp(r"C:\p\out\lib.rlib"),
            hash: BlobHash::of(b"output"),
            size: 6,
        }],
        lines: vec![],
        dep_info: Some(format!("{DEP}# env-dep:CARGO_MANIFEST_DIR=C:\\p\n")),
    };
    assert!(entry_from(&job, &cache_key(&job), capture(), 0).is_none());
    job.shared_cache = false;
    assert!(entry_from(&job, &cache_key(&job), capture(), 0).is_some());
}

/// Investigation boundary: output/cwd roles do not authorize erasing source
/// roots or any compiler, argument, environment or input identity.
#[test]
fn broader_sharing_probe_retains_registry_and_execution_identity() {
    let mut base = spec();
    base.shared_cache = true;
    base.cache_paths = vec![(cp(r"C:\p"), cp(r"C:\__crabfarm_v1\cwd"))];
    base.args
        .push(Arg::Path(cp(r"C:\registry\src\index\foo\src\lib.rs")));
    base.inputs
        .push(input(r"C:\registry\src\index\foo\src\lib.rs", b"file!()"));
    base.env.push((
        "REGISTRY_SOURCE".into(),
        EnvValue::Path(cp(r"C:\registry\src\index\foo")),
    ));
    let key = cache_key(&base);
    let changes: Vec<(&str, Edit)> = vec![
        (
            "registry source argument",
            Box::new(|s| {
                *s.args.last_mut().unwrap() = Arg::Path(cp(r"D:\registry\src\index\foo\src\lib.rs"))
            }),
        ),
        (
            "registry source input",
            Box::new(|s| {
                s.inputs.last_mut().unwrap().path = cp(r"D:\registry\src\index\foo\src\lib.rs")
            }),
        ),
        (
            "registry environment",
            Box::new(|s| {
                s.env.last_mut().unwrap().1 = EnvValue::Path(cp(r"D:\registry\src\index\foo"))
            }),
        ),
        (
            "compiler release",
            Box::new(|s| s.toolchain.release.push_str("-custom")),
        ),
        (
            "compiler commit",
            Box::new(|s| s.toolchain.commit_hash = "b".repeat(40)),
        ),
        (
            "compiler host",
            Box::new(|s| s.toolchain.host = "aarch64-apple-darwin".into()),
        ),
        (
            "target",
            Box::new(|s| s.target = "aarch64-apple-darwin".into()),
        ),
        (
            "debug flags",
            Box::new(|s| s.args.push(Arg::Plain("-Cdebuginfo=2".into()))),
        ),
        (
            "native/profile identity",
            Box::new(|s| s.link_profile = Some(BlobHash::of(b"profile"))),
        ),
        (
            "generated content",
            Box::new(|s| s.inputs.push(input(r"C:\generated\data", b"new"))),
        ),
        (
            "environment value",
            Box::new(|s| s.env.push(("PROBE".into(), EnvValue::Plain("new".into())))),
        ),
        (
            "logical role",
            Box::new(|s| s.cache_paths[0].1 = cp(r"C:\__crabfarm_v2\cwd")),
        ),
        ("policy marker", Box::new(|s| s.shared_cache = false)),
    ];
    for (name, change) in changes {
        let mut changed = base.clone();
        change(&mut changed);
        assert_ne!(cache_key(&changed), key, "{name} must remain exact");
    }
}

#[test]
fn executable_link_profiles_cannot_construct_cache_entries() {
    let mut job = spec();
    let capture = Captured {
        outputs: vec![EntryOutput {
            path: cp(r"C:\o\app.exe"),
            hash: BlobHash::of(b"exe"),
            size: 3,
        }],
        lines: vec![],
        dep_info: Some("C:\\p\\src\\lib.rs:\n".into()),
    };
    assert!(entry_from(&job, &cache_key(&job), capture.clone(), 1).is_some());
    let ordinary_key = cache_key(&job);
    job.link_profile = Some(BlobHash::of(b"verified executable environment"));
    assert_ne!(cache_key(&job), ordinary_key);
    assert!(entry_from(&job, &cache_key(&job), capture, 1).is_none());
}
