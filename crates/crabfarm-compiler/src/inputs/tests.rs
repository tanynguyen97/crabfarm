use super::*;
use crate::proto::PathStyle;
use std::fs;
use std::time::Duration;

fn write(p: &Path, data: &[u8]) {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).expect("mkdir");
    }
    fs::write(p, data).expect("write");
}

fn names(c: &Collected, root: &Path) -> Vec<String> {
    let mut v: Vec<String> = c
        .files
        .iter()
        .map(|(p, _, _)| {
            p.strip_prefix(root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    v.sort();
    v
}

fn collect_pkg(root: &Path) -> Collected {
    collect(root, None, &[], &[], true).expect("collect")
}

#[test]
fn input_limits_are_256_mib_per_file_and_2_gib_total() {
    assert_eq!(MAX_FILE, 256 * 1024 * 1024);
    assert_eq!(MAX_TOTAL, 2 * 1024 * 1024 * 1024);
}

#[test]
fn size_errors_distinguish_single_file_from_total() {
    let d = tempfile::tempdir().expect("tmp");
    let pkg = d.path().join("pkg");
    let out = d.path().join("out");
    write(&pkg.join("lib.rs"), b"12345");
    write(&out.join("gen.rs"), &[0u8; 11]);
    let file = collect_with_limits(&pkg, Some(&out), &[], &[], true, 10, 1000)
        .unwrap_err()
        .to_string();
    assert_eq!(
        file,
        "single input file is 11 bytes (per-file limit 10 bytes)"
    );
    let total = collect_with_limits(&pkg, Some(&out), &[], &[], true, 20, 15)
        .unwrap_err()
        .to_string();
    assert_eq!(
        total,
        "total job inputs are 16 bytes (total limit 15 bytes)"
    );
}

#[test]
fn native_library_file_cap_reports_size_and_limit() {
    let d = tempfile::tempdir().expect("tmp");
    let pkg = d.path().join("pkg");
    let native = d.path().join("native");
    write(&pkg.join("lib.rs"), b"x");
    write(&native.join("example.lib"), &[0u8; 11]);
    let search = vec![("native".into(), native)];
    let libs = vec![("static".into(), "example".into())];
    assert!(collect_with_limits(&pkg, None, &search, &libs, true, 11, 12).is_ok());
    let e = collect_with_limits(&pkg, None, &search, &libs, true, 10, 1000);
    assert!(
        matches!(
            e,
            Err(CollectError::FileTooLarge {
                size: 11,
                limit: 10
            })
        ),
        "{e:?}"
    );
}

#[test]
fn package_skips_target_git_and_dot_dirs() {
    let d = tempfile::tempdir().expect("tmp");
    let r = d.path();
    write(&r.join("Cargo.toml"), b"x");
    write(&r.join("src/lib.rs"), b"fn a(){}");
    write(
        &r.join("src/target/mod.rs"),
        b"nested module dir named target is source",
    );
    write(&r.join("target/debug/junk.rlib"), b"junk");
    write(&r.join(".git/HEAD"), b"ref");
    write(&r.join(".hidden/x.rs"), b"x");
    write(&r.join("src/.cache/y.rs"), b"y");
    // CF-19: dot-files at the package root hold credentials and local
    // settings; none of them leaves the machine. Deeper ones are source.
    write(&r.join(".gitignore"), b"x");
    write(&r.join(".env"), b"TOKEN=secret");
    write(&r.join(".npmrc"), b"//registry:_authToken=secret");
    write(&r.join("src/.keep"), b"a nested dot file is kept");
    let c = collect_pkg(r);
    assert_eq!(
        names(&c, r),
        vec!["Cargo.toml", "src/.keep", "src/lib.rs", "src/target/mod.rs"]
    );
    assert_eq!(c.total, c.files.iter().map(|f| f.1).sum::<u64>());
}

#[test]
fn files_over_max_file_are_skipped_in_package_but_fail_in_out_dir() {
    let d = tempfile::tempdir().expect("tmp");
    let pkg = d.path().join("pkg");
    let out = d.path().join("out");
    write(&pkg.join("small.rs"), b"12345");
    write(&pkg.join("big.bin"), &[0u8; 11]);
    let c = collect_with_limits(&pkg, None, &[], &[], true, 10, 1000).expect("collect");
    assert_eq!(names(&c, &pkg), vec!["small.rs"]);
    write(&out.join("gen.rs"), &[0u8; 11]);
    let e = collect_with_limits(&pkg, Some(&out), &[], &[], true, 10, 1000);
    assert!(
        matches!(
            e,
            Err(CollectError::FileTooLarge {
                size: 11,
                limit: 10
            })
        ),
        "{e:?}"
    );
}

#[test]
fn total_cap_is_enforced() {
    let d = tempfile::tempdir().expect("tmp");
    write(&d.path().join("a"), &[0u8; 6]);
    write(&d.path().join("b"), &[0u8; 6]);
    assert!(collect_with_limits(d.path(), None, &[], &[], true, 10, 12).is_ok());
    let e = collect_with_limits(d.path(), None, &[], &[], true, 10, 11);
    assert!(
        matches!(
            e,
            Err(CollectError::TotalTooLarge {
                size: 12,
                limit: 11
            })
        ),
        "{e:?}"
    );
}

#[test]
fn out_dir_is_collected_recursively_including_dot_dirs_and_deduped() {
    let d = tempfile::tempdir().expect("tmp");
    let pkg = d.path().join("pkg");
    let out = d.path().join("out");
    write(&pkg.join("lib.rs"), b"x");
    write(&out.join("a/gen.rs"), b"gen");
    write(&out.join(".hidden/h.rs"), b"h");
    let c = collect(&pkg, Some(&out), &[], &[], true).expect("collect");
    assert_eq!(
        names(&c, d.path()),
        vec!["out/.hidden/h.rs", "out/a/gen.rs", "pkg/lib.rs"]
    );
    // OUT_DIR inside the package dir is not listed twice.
    let inner = pkg.join("gen");
    write(&inner.join("g.rs"), b"g");
    let c = collect(&pkg, Some(&inner), &[], &[], true).expect("collect");
    assert_eq!(
        c.files
            .iter()
            .filter(|(p, _, _)| p.ends_with("g.rs"))
            .count(),
        1
    );
    // A missing OUT_DIR is an error, not silently empty.
    assert!(matches!(
        collect(&pkg, Some(&d.path().join("nope")), &[], &[], true),
        Err(CollectError::Io(_))
    ));
}

#[test]
fn native_libs_msvc_and_unix_names_and_search_kinds() {
    let d = tempfile::tempdir().expect("tmp");
    let pkg = d.path().join("pkg");
    write(&pkg.join("lib.rs"), b"x");
    let libs = d.path().join("libs");
    write(&libs.join("foo.lib"), b"msvc");
    write(&libs.join("libbar.a"), b"unix");
    let dirs = vec![("native".to_string(), libs.clone())];
    let wanted = |n: &str| vec![("static".to_string(), n.to_string())];
    let c = collect(&pkg, None, &dirs, &wanted("foo"), true).expect("msvc");
    assert!(c.files.iter().any(|(p, _, _)| p.ends_with("foo.lib")));
    let c = collect(&pkg, None, &dirs, &wanted("bar"), false).expect("unix");
    assert!(c.files.iter().any(|(p, _, _)| p.ends_with("libbar.a")));
    // `all` dirs count, `dependency` dirs do not.
    let all = vec![("all".to_string(), libs.clone())];
    assert!(collect(&pkg, None, &all, &wanted("foo"), true).is_ok());
    let dep = vec![("dependency".to_string(), libs.clone())];
    assert!(
        matches!(collect(&pkg, None, &dep, &wanted("foo"), true), Err(CollectError::MissingNativeLib(n)) if n == "foo")
    );
    // Wrong naming scheme for the target is missing, not found.
    assert!(matches!(
        collect(&pkg, None, &dirs, &wanted("bar"), true),
        Err(CollectError::MissingNativeLib(_))
    ));
    // Modifier kinds still count as static; dylibs are never collected.
    let modded = vec![("static:+bundle".to_string(), "foo".to_string())];
    assert!(collect(&pkg, None, &dirs, &modded, true).is_ok());
    let dyn_libs = vec![("dylib".to_string(), "nonexistent".to_string())];
    assert!(collect(&pkg, None, &dirs, &dyn_libs, true).is_ok());
}

#[test]
fn symlinks_are_not_followed_out_of_the_package() {
    let d = tempfile::tempdir().expect("tmp");
    let pkg = d.path().join("pkg");
    write(&pkg.join("real.rs"), b"real");
    write(&d.path().join("outside.rs"), b"secret");
    write(&d.path().join("outside_dir/x.rs"), b"x");
    let mk_file = |target: &Path, link: &Path| -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(target, link).is_ok()
        }
    };
    let mk_dir = |target: &Path, link: &Path| -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(target, link).is_ok()
        }
    };
    // Creating symlinks may need a privilege on Windows; without it there is nothing to test.
    if !mk_file(&pkg.join("real.rs"), &pkg.join("inside_link.rs")) {
        eprintln!("symlinks not available here, skipping");
        return;
    }
    assert!(mk_file(
        &d.path().join("outside.rs"),
        &pkg.join("outside_link.rs")
    ));
    assert!(mk_dir(&d.path().join("outside_dir"), &pkg.join("dir_link")));
    assert!(mk_dir(&pkg, &pkg.join("self_loop")));
    let c = collect_pkg(&pkg);
    // A link to a file inside is recorded (under the link path); outside and dir links are not.
    assert_eq!(names(&c, &pkg), vec!["inside_link.rs", "real.rs"]);
}

#[test]
fn hash_cache_matches_blake3_and_reuses_entries() {
    let d = tempfile::tempdir().expect("tmp");
    let f = d.path().join("f.rs");
    write(&f, b"hello world");
    // Make the stamp old enough to be cached.
    let old = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&f)
        .expect("open")
        .set_modified(old)
        .expect("mtime");
    let client = ClientPath::parse(PathStyle::Windows, r"C:\p\f.rs").expect("path");
    let mut cache = HashCache::default();
    let (h, size) = cache.hash(&client, &f).expect("hash");
    assert_eq!(h, BlobHash::of(b"hello world"));
    assert_eq!(size, 11);
    assert_eq!(cache.entries.len(), 1);
    // Poison the entry: a matching (size, mtime) must return the cached hash without reading.
    let (s, m, _) = cache.entries[&client];
    let fake = BlobHash([7; 32]);
    cache.entries.insert(client.clone(), (s, m, fake));
    assert_eq!(cache.hash(&client, &f).expect("hash").0, fake);
    // Same size, new mtime: rehashed.
    fs::File::options()
        .write(true)
        .open(&f)
        .expect("open")
        .set_modified(old + Duration::from_secs(5))
        .expect("mtime");
    assert_eq!(
        cache.hash(&client, &f).expect("hash").0,
        BlobHash::of(b"hello world")
    );
    // Different content and size: rehashed.
    write(&f, b"changed content");
    fs::File::options()
        .write(true)
        .open(&f)
        .expect("open")
        .set_modified(old)
        .expect("mtime");
    let (h, size) = cache.hash(&client, &f).expect("hash");
    assert_eq!((h, size), (BlobHash::of(b"changed content"), 15));
}

#[test]
fn hash_cache_does_not_remember_fresh_files() {
    let d = tempfile::tempdir().expect("tmp");
    let f = d.path().join("fresh.rs");
    write(&f, b"just written");
    let client = ClientPath::parse(PathStyle::Posix, "/p/fresh.rs").expect("path");
    let mut cache = HashCache::default();
    let (h, _) = cache.hash(&client, &f).expect("hash");
    assert_eq!(h, BlobHash::of(b"just written"));
    assert!(
        cache.entries.is_empty(),
        "a file modified a moment ago must not be cached"
    );
}

#[test]
fn hash_cache_errors_and_persistence() {
    let d = tempfile::tempdir().expect("tmp");
    let client = ClientPath::parse(PathStyle::Posix, "/p/x").expect("path");
    let mut cache = HashCache::default();
    assert!(cache.hash(&client, &d.path().join("missing")).is_err());
    assert!(
        cache.hash(&client, d.path()).is_err(),
        "a directory is not hashable"
    );
    // The persisted form (postcard) round-trips, including a pre-1970 mtime.
    cache
        .entries
        .insert(client.clone(), (3, -5, BlobHash([1; 32])));
    let bytes = postcard::to_stdvec(&cache).expect("encode");
    let back: HashCache = postcard::from_bytes(&bytes).expect("decode");
    assert_eq!(back.entries[&client], (3, -5, BlobHash([1; 32])));
}

#[test]
fn hash_streams_files_larger_than_the_read_buffer() {
    let d = tempfile::tempdir().expect("tmp");
    let f = d.path().join("big.bin");
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    write(&f, &data);
    let client = ClientPath::parse(PathStyle::Posix, "/p/big.bin").expect("path");
    let (h, size) = HashCache::default().hash(&client, &f).expect("hash");
    assert_eq!(h, BlobHash::of(&data));
    assert_eq!(size, 300_000);
}

/// CF-43: a build script that bakes the submitter's literal package path
/// into a generated `.rs` file in `OUT_DIR` (like `khronos_api`) cannot
/// compile inside a peer's sandbox.
#[test]
fn out_dir_rs_embedding_package_path_is_refused() {
    let d = tempfile::tempdir().expect("tmp");
    let pkg = d.path().join("khronos_api-3.1.0");
    let out = d.path().join("out");
    write(
        &pkg.join("src/lib.rs"),
        b"include!(concat!(env!(\"OUT_DIR\"), \"/exts.rs\"));",
    );
    write(&pkg.join("api_webgl/ext.xml"), b"<xml/>");
    let embedded = format!(
        "pub const X: &[u8] = include_bytes!(r\"{}\");\n",
        pkg.join("api_webgl/ext.xml").display()
    );
    write(&out.join("exts.rs"), embedded.as_bytes());
    assert!(
        matches!(
            collect(&pkg, Some(&out), &[], &[], true),
            Err(CollectError::EmbeddedLocalPath)
        ),
        "OUT_DIR .rs file with hardcoded package path must not go remote"
    );
    // Escaped backslash and forward-slash forms are caught too.
    let escaped = format!(
        "pub const X: &[u8] = include_bytes!(\"{}\");\n",
        pkg.join("api_webgl/ext.xml")
            .display()
            .to_string()
            .replace('\\', "\\\\")
    );
    write(&out.join("exts.rs"), escaped.as_bytes());
    assert!(matches!(
        collect(&pkg, Some(&out), &[], &[], true),
        Err(CollectError::EmbeddedLocalPath)
    ));
    let slashed = format!(
        "pub const X: &[u8] = include_bytes!(\"{}\");\n",
        pkg.join("api_webgl/ext.xml")
            .display()
            .to_string()
            .replace('\\', "/")
    );
    write(&out.join("exts.rs"), slashed.as_bytes());
    assert!(matches!(
        collect(&pkg, Some(&out), &[], &[], true),
        Err(CollectError::EmbeddedLocalPath)
    ));
    // A comment mentioning the path, or normal generated code, stays remote-eligible.
    let comment = format!(
        "// generated from {}\npub const X: &str = \"ok\";\n",
        pkg.display()
    );
    write(&out.join("exts.rs"), comment.as_bytes());
    assert!(collect(&pkg, Some(&out), &[], &[], true).is_ok());

    // Embedding OUT_DIR itself is caught too.
    let out_embed = format!(
        "pub const DATA: &[u8] = include_bytes!(r\"{}\");\n",
        out.join("blob.bin").display()
    );
    write(&out.join("exts.rs"), out_embed.as_bytes());
    assert!(matches!(
        collect(&pkg, Some(&out), &[], &[], true),
        Err(CollectError::EmbeddedLocalPath)
    ));

    // Non-UTF-8 generated `.rs` fails closed (runs locally).
    write(&out.join("exts.rs"), b"\xff\xfeinvalid utf8");
    assert!(matches!(
        collect(&pkg, Some(&out), &[], &[], true),
        Err(CollectError::EmbeddedLocalPath)
    ));

    // OUT_DIR nested inside package_dir (non-target dir) is still checked.
    let nested_out = pkg.join("gen_out");
    let nested_embed = format!(
        "pub const X: &[u8] = include_bytes!(r\"{}\");\n",
        pkg.join("api_webgl/ext.xml").display()
    );
    write(&nested_out.join("nested.rs"), nested_embed.as_bytes());
    assert!(matches!(
        collect(&pkg, Some(&nested_out), &[], &[], true),
        Err(CollectError::EmbeddedLocalPath)
    ));
}
