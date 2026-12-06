use super::*;
fn cp(p: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Posix, p).unwrap()
}
fn candidate() -> RemoteCandidate {
    let args = [
        "--crate-name",
        "probe",
        "/home/user/.cargo/registry/src/test/probe/src/lib.rs",
        "--crate-type=lib",
        "--out-dir",
        "/build/a/out",
    ]
    .map(String::from);
    let crate::rustc_args::Classified::Remote(c) = crate::rustc_args::classify(
        &args,
        &crate::rustc_args::ClassifyOptions {
            host_triple: "x86_64-unknown-linux-gnu",
            cwd: std::path::Path::new("/work/a"),
            style: PathStyle::Posix,
            strip_incremental: false,
        },
    ) else {
        panic!("candidate")
    };
    c
}
#[test]
fn policy_declines_generated_primary_native_proc_macro_and_ambiguous_jobs() {
    let env = vec![(
        "CARGO_MANIFEST_DIR".into(),
        EnvValue::Path(cp("/home/user/.cargo/registry/src/test/probe")),
    )];
    let c = candidate();
    let roots = policy(&c, &cp("/work/a"), &env).unwrap();
    assert_eq!(
        cache_path(&c.out_dir, &roots, false),
        cp("/__crabfarm_v1/out")
    );
    for variable in ["OUT_DIR", "CARGO_PRIMARY_PACKAGE"] {
        let mut e = env.clone();
        e.push((variable.into(), EnvValue::Plain("set".into())));
        assert!(policy(&c, &cp("/work/a"), &e).is_none());
    }
    let mut bad = c.clone();
    bad.is_proc_macro = true;
    assert!(policy(&bad, &cp("/work/a"), &env).is_none());
    let mut bad = c.clone();
    bad.link_libs.push(("static".into(), "foo".into()));
    assert!(policy(&bad, &cp("/work/a"), &env).is_none());
    assert!(policy(&c, &cp("/"), &env).is_none());
    let mut bad = c;
    bad.args.push(Arg::RemapFrom {
        from: cp("/a"),
        to: "b".into(),
    });
    assert!(policy(&bad, &cp("/work/a"), &env).is_none());
}
#[test]
fn relocation_matches_roles_and_preserves_unrelated_source_paths() {
    let producer = vec![(cp("/build/a/out"), cp("/__crabfarm_v1/out"))];
    let requester = vec![(cp("/build/b/out"), cp("/__crabfarm_v1/out"))];
    assert_eq!(
        relocate_path(&cp("/build/a/out/lib.rmeta"), &producer, &requester),
        cp("/build/b/out/lib.rmeta")
    );
    assert_eq!(
        relocate_path(&cp("/build/a/other"), &producer, &requester),
        cp("/build/a/other")
    );
    assert!(relocation(&producer, &[]).is_none());
    assert_eq!(
        relocation(&producer, &requester)
            .unwrap()
            .dep_info("/build/a/out/lib.d: /src/lib.rs\n"),
        "/build/b/out/lib.d: /src/lib.rs\n"
    );
}

#[test]
fn extern_roles_keep_identity_across_pipelined_and_finished_locations() {
    let env = vec![(
        "CARGO_MANIFEST_DIR".into(),
        EnvValue::Path(cp("/home/user/.cargo/registry/src/test/probe")),
    )];
    let mut first = candidate();
    first
        .search_dirs
        .push(("dependency".into(), cp("/build/a/deps")));
    first.externs.push(cp("/build/a/unit/libdep-123.rmeta"));
    let producer = policy(&first, &cp("/work/a"), &env).unwrap();
    let mut second = first.clone();
    second.out_dir = cp("/build/b/out");
    second.search_dirs[0].1 = cp("/build/b/deps");
    second.externs[0] = cp("/build/b/deps/libdep-123.rmeta");
    let requester = policy(&second, &cp("/work/b"), &env).unwrap();
    assert_eq!(
        cache_path(&first.externs[0], &producer, false),
        cache_path(&second.externs[0], &requester, false)
    );
    assert_eq!(
        relocate_path(&first.externs[0], &producer, &requester),
        second.externs[0]
    );
    assert!(relocation(&producer, &requester).is_some());
    second.externs[0] = cp("/build/b/deps/libdep-456.rmeta");
    let changed = policy(&second, &cp("/work/b"), &env).unwrap();
    assert!(relocation(&producer, &changed).is_none());
    second.externs.push(second.externs[0].clone());
    assert!(policy(&second, &cp("/work/b"), &env).is_none());
    second.externs = vec![cp("/build/b/deps/macro.dll")];
    assert!(policy(&second, &cp("/work/b"), &env).is_none());
}
