use super::*;

fn cp(p: &Path) -> ClientPath {
    ClientPath::from_local(p, Path::new(".")).expect("absolute test path")
}

fn make(dir: &Path, name: &str, body: &str) -> ClientPath {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    cp(&p)
}

fn rewind_mtime(p: &ClientPath) {
    let before = stamp(&p.to_local()).unwrap();
    let time = UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    std::fs::File::options()
        .write(true)
        .open(p.to_local())
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(time))
        .unwrap();
    assert_ne!(stamp(&p.to_local()).unwrap().1, before.1);
}

#[test]
fn timestamp_only_change_preserves_transitive_closure_and_doctor_state() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rmeta", "metadata");
    let b = make(d.path(), "libb.rmeta", "dependent");
    let mut g = DepGraph::default();
    g.record(std::slice::from_ref(&a), &[]);
    g.record(std::slice::from_ref(&b), std::slice::from_ref(&a));
    // Cargo rewinds check artifacts after the wrapper/node has finished.
    rewind_mtime(&a);
    assert_eq!(g.state_of(&a), Some(true));
    assert_eq!(g.closure(std::slice::from_ref(&b)), Ok(vec![b, a]));
}

#[test]
fn timestamp_only_change_is_verified_after_reload() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rmeta", "metadata");
    let mut g = DepGraph::default();
    g.record(std::slice::from_ref(&a), &[]);
    let file = d.path().join("depgraph.bin");
    g.save(&file).unwrap();
    rewind_mtime(&a);
    let back = DepGraph::load(&file);
    assert_eq!(back.closure(std::slice::from_ref(&a)), Ok(vec![a]));
}

#[test]
fn same_size_content_change_with_new_timestamp_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rmeta", "original");
    let mut g = DepGraph::default();
    g.record(std::slice::from_ref(&a), &[]);
    std::fs::write(a.to_local(), "modified").unwrap();
    rewind_mtime(&a);
    assert_eq!(g.state_of(&a), Some(false));
    assert_eq!(
        g.closure(std::slice::from_ref(&a)),
        Err(Unknown::Changed(a))
    );
}

#[test]
fn missing_recorded_file_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rmeta", "metadata");
    let mut g = DepGraph::default();
    g.record(std::slice::from_ref(&a), &[]);
    std::fs::remove_file(a.to_local()).unwrap();
    assert_eq!(g.state_of(&a), Some(false));
    assert_eq!(
        g.closure(std::slice::from_ref(&a)),
        Err(Unknown::Changed(a))
    );
}

#[test]
fn legacy_records_preserve_exact_stamps_but_do_not_trust_timestamp_changes() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rmeta", "metadata");
    let (size, mtime_ns) = stamp(&a.to_local()).unwrap();
    let old = LegacyDepGraph {
        entries: HashMap::from([(
            a.clone(),
            LegacyEntry {
                size,
                mtime_ns,
                externs: vec![],
                pending_since: None,
            },
        )]),
    };
    let file = d.path().join("depgraph.bin");
    std::fs::write(&file, postcard::to_stdvec(&old).unwrap()).unwrap();
    let mut back = DepGraph::load(&file);
    assert_eq!(back.state_of(&a), Some(true));
    back.save(&file).unwrap();
    assert!(std::fs::read(&file).unwrap().starts_with(FORMAT_HEADER));
    let back = DepGraph::load(&file);
    rewind_mtime(&a);
    assert_eq!(back.state_of(&a), Some(false));
    assert_eq!(
        back.closure(std::slice::from_ref(&a)),
        Err(Unknown::Changed(a))
    );
}

#[test]
fn timestamp_fallback_never_learns_replacement_content() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rmeta", "original");
    let mut g = DepGraph::default();
    g.record(std::slice::from_ref(&a), &[]);
    rewind_mtime(&a);
    assert_eq!(g.state_of(&a), Some(true));
    std::fs::write(a.to_local(), "modified").unwrap();
    rewind_mtime(&a);
    assert_eq!(g.state_of(&a), Some(false));
}

#[test]
fn proc_macro_transitive_rlib_accepts_timestamp_only_change() {
    let d = tempfile::tempdir().unwrap();
    let a_meta = make(d.path(), "liba.rmeta", "metadata");
    let a_lib = make(d.path(), "liba.rlib", "library");
    let b = make(d.path(), "libb.rlib", "dependent");
    let mut g = DepGraph::default();
    g.record(&[a_meta.clone(), a_lib.clone()], &[]);
    g.record(std::slice::from_ref(&b), &[a_meta]);
    rewind_mtime(&a_lib);
    assert_eq!(
        g.closure_for(std::slice::from_ref(&b), true),
        Ok(vec![b, a_lib])
    );
}

#[test]
fn unstable_hash_stamp_is_rejected_and_corrupt_cache_is_empty() {
    let d = tempfile::tempdir().unwrap();
    let a = make(d.path(), "liba.rmeta", "metadata");
    let old = stamp(&a.to_local()).unwrap();
    rewind_mtime(&a);
    assert_eq!(stable_hash(&a.to_local(), old), None);
    let file = d.path().join("depgraph.bin");
    std::fs::write(&file, FORMAT_HEADER).unwrap();
    assert!(DepGraph::load(&file).is_empty());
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

#[test]
fn announced_local_outputs_require_fresh_evidence_and_keep_the_first_hash() {
    let dir = tempfile::tempdir().unwrap();
    let artifact = make(dir.path(), "libunit.rmeta", "old");
    let output = std::slice::from_ref(&artifact);
    let local = artifact.to_local();
    let mut graph = DepGraph::default();
    let generation = graph.begin_announced(output, &[]);
    graph.announce_owned(generation, Completion::collect_bounded(output, 1024));
    assert_eq!(
        graph.closure(output),
        Err(Unknown::NotRecorded(artifact.clone()))
    );

    std::fs::write(&local, "metadata from rustc").unwrap();
    graph.announce_owned(generation, Completion::collect_bounded(output, 1024));
    assert_eq!(graph.closure(output).unwrap(), output);
    std::fs::write(&local, "different metadata after notification").unwrap();
    graph.announce_owned(generation, Completion::collect_bounded(output, 1024));
    assert_eq!(
        graph.closure(output),
        Err(Unknown::Changed(artifact.clone()))
    );
    graph.complete_owned(generation, Completion::collect(output));
    assert_eq!(
        graph.closure(output),
        Err(Unknown::NotRecorded(artifact.clone()))
    );
    assert_eq!(graph.state_of(&artifact), None);
}

#[test]
fn announced_local_outputs_survive_success_only_and_never_learn_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let artifact = make(dir.path(), "libunit.rmeta", "old");
    let output = std::slice::from_ref(&artifact);
    let local = artifact.to_local();
    let mut graph = DepGraph::default();
    let generation = graph.begin_announced(output, &[]);
    std::fs::write(&local, "announced before failed codegen").unwrap();
    graph.announce_owned(generation, Completion::collect_bounded(output, 1024));
    assert!(graph.closure(output).is_ok());
    graph.abandon_owned(output, generation);
    assert!(graph.closure(output).is_err());

    let generation = graph.begin_announced(output, &[]);
    std::fs::write(&local, "announced then removed").unwrap();
    graph.announce_owned(generation, Completion::collect_bounded(output, 1024));
    std::fs::remove_file(&local).unwrap();
    assert_eq!(
        graph.closure(output),
        Err(Unknown::Changed(artifact.clone()))
    );
    graph.complete_owned(generation, Completion::collect(output));
    assert!(graph.closure(output).is_err());

    let generation = graph.begin_announced(output, &[]);
    std::fs::write(&local, "verified output").unwrap();
    graph.announce_owned(generation, Completion::collect_bounded(output, 1024));
    graph.complete_owned(generation, Completion::collect(output));
    let persisted = dir.path().join("depgraph.bin");
    graph.save(&persisted).unwrap();
    assert_eq!(DepGraph::load(&persisted).closure(output).unwrap(), output);
}
