use super::*;

fn cp(p: &Path) -> ClientPath {
    ClientPath::from_local(p, Path::new(".")).expect("absolute test path")
}

fn make(dir: &Path, name: &str, body: &str) -> ClientPath {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    cp(&p)
}

#[test]
fn closure_is_transitive_and_deduplicated() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rlib", "a");
    let b = make(d.path(), "libb.rlib", "b");
    let c = make(d.path(), "libc.rlib", "c");
    let mut g = DepGraph::default();
    g.record(std::slice::from_ref(&a), &[]);
    g.record(std::slice::from_ref(&b), std::slice::from_ref(&a));
    g.record(std::slice::from_ref(&c), &[a.clone(), b.clone()]);
    let got = g.closure(std::slice::from_ref(&c)).unwrap();
    assert_eq!(got.len(), 3);
    for p in [&a, &b, &c] {
        assert!(got.contains(p));
    }
}

#[test]
fn unknown_file_is_reported() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rlib", "a");
    let g = DepGraph::default();
    assert_eq!(
        g.closure(std::slice::from_ref(&a)),
        Err(Unknown::NotRecorded(a))
    );
}

#[test]
fn unknown_indirect_dependency_is_reported() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rlib", "a");
    let b = make(d.path(), "libb.rlib", "b");
    let mut g = DepGraph::default();
    // b was built from a, but a itself was never seen.
    g.record(std::slice::from_ref(&b), std::slice::from_ref(&a));
    assert_eq!(
        g.closure(std::slice::from_ref(&b)),
        Err(Unknown::NotRecorded(a))
    );
}

#[test]
fn changed_file_is_reported() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rlib", "a");
    let mut g = DepGraph::default();
    g.record(std::slice::from_ref(&a), &[]);
    assert!(g.closure(std::slice::from_ref(&a)).is_ok());
    // Different size, so the check does not depend on mtime granularity.
    std::fs::write(a.to_local(), "aaaa").unwrap();
    assert_eq!(
        g.closure(std::slice::from_ref(&a)),
        Err(Unknown::Changed(a))
    );
}

#[test]
fn pending_entry_counts_until_it_expires() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rmeta", "a");
    let mut g = DepGraph::default();
    g.begin_at(std::slice::from_ref(&a), &[], 1000);
    assert!(g.closure_at(std::slice::from_ref(&a), 1100, false).is_ok());
    assert_eq!(
        g.closure_at(std::slice::from_ref(&a), 1000 + PENDING_TTL_SECS + 1, false),
        Err(Unknown::NotRecorded(a))
    );
}

#[test]
fn failed_invocation_drops_its_entry() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rlib", "a");
    let mut g = DepGraph::default();
    g.begin(std::slice::from_ref(&a), &[]);
    g.finish(std::slice::from_ref(&a), false);
    assert!(g.closure(std::slice::from_ref(&a)).is_err());
}

#[test]
fn persists_stamped_entries_only() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rlib", "a");
    let b = make(d.path(), "libb.rlib", "b");
    let mut g = DepGraph::default();
    g.record(std::slice::from_ref(&a), &[]);
    g.begin(std::slice::from_ref(&b), &[]);
    let file = d.path().join("depgraph.bin");
    g.save(&file).unwrap();
    let back = DepGraph::load(&file);
    assert!(back.closure(std::slice::from_ref(&a)).is_ok());
    assert!(back.closure(std::slice::from_ref(&b)).is_err());
}

#[test]
fn proc_macro_libraries_are_recognised() {
    let p = |s: &str| ClientPath {
        style: crate::proto::PathStyle::Posix,
        path: s.into(),
    };
    assert!(is_proc_macro_lib(&p("/t/deps/derive_mac-1.dll")));
    assert!(is_proc_macro_lib(&p("/t/deps/libderive_mac-1.so")));
    assert!(!is_proc_macro_lib(&p("/t/deps/libcore_lib-1.rlib")));
    assert!(!is_proc_macro_lib(&p("/t/deps/libcore_lib-1.rmeta")));
}

/// CF-41: a pipelined intermediate `lib` crate records `.rmeta` for its
/// dependency; when a proc macro links against that intermediate `.rlib`,
/// the transitive closure must ship the dependency's `.rlib` too.
#[test]
fn proc_macro_closure_includes_transitive_rlib_when_intermediate_was_pipelined() {
    let d = tempfile::tempdir().unwrap();
    let a_rmeta = make(d.path(), "libunicode_ident-1.rmeta", "meta");
    let a_rlib = make(d.path(), "libunicode_ident-1.rlib", "rlib");
    let b_rmeta = make(d.path(), "libproc_macro2-2.rmeta", "meta2");
    let b_rlib = make(d.path(), "libproc_macro2-2.rlib", "rlib2");
    let mut g = DepGraph::default();
    g.record(&[a_rmeta.clone(), a_rlib.clone()], &[]);
    // Pipelining: proc_macro2 was compiled against unicode_ident's .rmeta.
    g.record(
        &[b_rmeta.clone(), b_rlib.clone()],
        std::slice::from_ref(&a_rmeta),
    );
    // A normal lib crate still gets the `.rmeta` it was pipelined against.
    let lib_got = g.closure(std::slice::from_ref(&b_rlib)).unwrap();
    assert!(lib_got.contains(&a_rmeta), "{lib_got:?}");
    // A proc macro needs the transitive `.rlib` to link.
    let pm_got = g.closure_for(std::slice::from_ref(&b_rlib), true).unwrap();
    assert!(
        pm_got.contains(&a_rlib),
        "missing transitive rlib {a_rlib:?} in {pm_got:?}"
    );
    // If that `.rlib` changed on disk, closure_for notices it too.
    std::fs::write(a_rlib.to_local(), "rlib-modified").unwrap();
    assert_eq!(
        g.closure_for(std::slice::from_ref(&b_rlib), true),
        Err(Unknown::Changed(a_rlib))
    );
    // Missing sibling .rlib fails safe to local with NotRecorded rather
    // than shipping a transitive .rmeta that rustc cannot link into a proc macro.
    let orphan_rmeta = make(d.path(), "liborphan-1.rmeta", "meta");
    let mid_orphan = make(d.path(), "libmid_orphan-1.rlib", "mid");
    g.begin(std::slice::from_ref(&orphan_rmeta), &[]);
    g.finish(std::slice::from_ref(&orphan_rmeta), true);
    g.begin(
        std::slice::from_ref(&mid_orphan),
        std::slice::from_ref(&orphan_rmeta),
    );
    g.finish(std::slice::from_ref(&mid_orphan), true);
    let err = g
        .closure_for(&[mid_orphan], true)
        .expect_err("missing sibling rlib must fail safe");
    assert!(matches!(err, Unknown::NotRecorded(ref p) if p.path.ends_with("liborphan-1.rlib")));

    // Windows uppercase .RMETA promotes to sibling .rlib as well.
    let win_upper =
        ClientPath::parse(crate::proto::PathStyle::Windows, r"C:\deps\LIBFOO-1.RMETA").unwrap();
    assert_eq!(
        sibling_rlib(&win_upper).map(|p| p.path),
        Some(r"C:\deps\LIBFOO-1.rlib".into())
    );
}
