use super::*;
use crate::proto::NodeId;

fn st(name: &str) -> Status {
    Status {
        node_id: NodeId([1; 16]),
        node_name: name.into(),
        host_triple: "x86_64-pc-windows-msvc".into(),
        slots_total: 16,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    }
}

fn healthy() -> Facts {
    let exe = std::env::current_exe().unwrap();
    Facts {
        on_path: Some(exe.clone()),
        exe,
        in_farm: true,
        node_running: true,
        node: Some(NodeView {
            local: st("me"),
            peers: vec![(
                PeerInfo {
                    node_id: NodeId([2; 16]),
                    node_name: "desktop".into(),
                    addrs: vec![],
                    last_seen: 1,
                },
                Some(st("desktop")),
            )],
            counters: vec![(
                format!("reach.{}", NodeId([2; 16]).to_hex()),
                Reach::Direct.code(),
            )],
        }),
        autostart: Some(service::Status {
            autostart: true,
            stale: false,
            node_running: true,
        }),
        ..Facts::default()
    }
}

fn worst(f: &[Finding]) -> Level {
    f.iter().map(|x| x.level).max().unwrap()
}

#[test]
fn a_healthy_machine_has_nothing_to_report() {
    let f = diagnose(&healthy());
    assert_eq!(worst(&f), Level::Ok, "{}", render(&f));
    assert!(render(&f).contains("desktop is online and takes jobs directly"));
}

#[test]
fn a_wrapper_in_the_environment_is_named_with_the_way_out() {
    let mut x = healthy();
    x.env_wrappers = vec![("RUSTC_WRAPPER".into(), "sccache".into())];
    let f = diagnose(&x);
    let r = render(&f);
    assert_eq!(worst(&f), Level::Problem, "{r}");
    assert!(
        r.contains("RUSTC_WRAPPER=sccache") && r.contains("UnknownDependency"),
        "{r}"
    );
    assert!(
        r.contains("CRABFARM_INNER_WRAPPER=sccache") && r.contains("crabfarm cargo build"),
        "{r}"
    );
}

#[test]
fn a_stopped_node_is_started_by_fix_only_in_a_farm() {
    let mut x = healthy();
    x.node = None;
    x.node_running = false;
    let f = diagnose(&x);
    assert!(
        f.iter().any(|y| y.fix == Some(Fix::StartNode)),
        "{}",
        render(&f)
    );
    x.in_farm = false;
    let f = diagnose(&x);
    assert!(
        f.iter().all(|y| y.fix != Some(Fix::StartNode)),
        "{}",
        render(&f)
    );
    assert!(render(&f).contains("in no farm"));
}

#[test]
fn reachability_is_explained_per_peer() {
    let mut x = healthy();
    let id = format!("reach.{}", NodeId([2; 16]).to_hex());
    x.node.as_mut().unwrap().counters = vec![(id.clone(), Reach::DialBack.code())];
    let r = render(&diagnose(&x));
    assert!(r.contains("connects back for every job (dial-back)"), "{r}");
    x.node.as_mut().unwrap().counters = vec![(id, Reach::Failing.code())];
    let f = diagnose(&x);
    assert_eq!(worst(&f), Level::Problem);
    assert!(render(&f).contains("fail in both directions"));
}

#[test]
fn unknown_libraries_in_the_project_point_at_a_clean_build() {
    let mut x = healthy();
    x.node
        .as_mut()
        .unwrap()
        .counters
        .push(("local.UnknownDependency".into(), 50));
    x.project = Some(Project {
        root: PathBuf::from("proj"),
        config_wrapper: None,
        libs: Some(Libs {
            dir: PathBuf::from("proj/target"),
            total: 300,
            unrecorded: 120,
            changed: 3,
        }),
    });
    let f = diagnose(&x);
    let r = render(&f);
    assert!(
        r.contains("123 of 300 libraries") && r.contains("cargo clean"),
        "{r}"
    );
    assert_eq!(worst(&f), Level::Warn, "{r}");
}

#[test]
fn the_library_scan_tells_recorded_changed_and_unknown_apart() {
    let d = tempfile::tempdir().unwrap();
    let deps = d.path().join("target/debug/deps");
    let cross = d
        .path()
        .join("target/x86_64-unknown-linux-gnu/release/deps");
    std::fs::create_dir_all(&deps).unwrap();
    std::fs::create_dir_all(&cross).unwrap();
    let rec = deps.join("liba-1.rmeta");
    let chg = deps.join("libb-2.rlib");
    let unk = cross.join("libc-3.rlib");
    for p in [&rec, &chg, &unk] {
        std::fs::write(p, b"x").unwrap();
    }
    std::fs::write(deps.join("a-1.d"), b"not a library").unwrap();
    let mut g = crate::depgraph::DepGraph::default();
    let cp = |p: &Path| crate::proto::ClientPath::from_local(p, Path::new(".")).unwrap();
    g.record(&[cp(&rec), cp(&chg)], &[]);
    std::fs::write(&chg, b"rebuilt elsewhere").unwrap();
    let l = scan_libs(&d.path().join("target"), &g);
    assert_eq!((l.total, l.unrecorded, l.changed), (3, 1, 1), "{l:?}");
}

/// CF-44: `cargo clippy --all-targets` writes 0-byte `.rmeta` files for
/// `--test` targets; `scan_libs` must not count them as real libraries.
#[test]
fn zero_byte_rmeta_files_from_clippy_tests_are_ignored() {
    let d = tempfile::tempdir().unwrap();
    let deps = d.path().join("target/debug/deps");
    std::fs::create_dir_all(&deps).unwrap();
    std::fs::write(deps.join("libtest_bin-1.rmeta"), b"").unwrap();
    let g = crate::depgraph::DepGraph::default();
    let l = scan_libs(&d.path().join("target"), &g);
    assert_eq!((l.total, l.unrecorded, l.changed), (0, 0, 0), "{l:?}");
}

/// CF-45: when doctor finds a warning or problem, it tells the user where
/// the log lives and how to enable debug logs.
#[test]
fn doctor_shows_debug_log_hint_on_warning_or_problem() {
    let mut x = healthy();
    x.node = None;
    x.node_running = false;
    let r = render(&diagnose(&x));
    assert!(
        r.contains("CRABFARM_LOG=debug"),
        "missing debug log hint:\n{r}"
    );
}

#[test]
fn non_accepting_peer_is_noted_by_doctor() {
    let mut x = healthy();
    x.node.as_mut().unwrap().peers[0]
        .1
        .as_mut()
        .unwrap()
        .accepting = false;
    let f = diagnose(&x);
    let r = render(&f);
    assert!(
        r.contains("does not accept remote jobs"),
        "missing non-accepting note:\n{r}"
    );
    assert_eq!(worst(&f), Level::Note);
}

#[test]
fn tail_log_handles_missing_small_and_large_files() {
    let d = tempfile::tempdir().unwrap();
    let missing = tail_log(&d.path().join("nope.log"), 50, 1024);
    assert!(!missing.exists);
    assert!(missing.lines.is_empty());

    let log = d.path().join("node.log");
    std::fs::write(&log, "line1\nline2\nline3\nline4\n").unwrap();
    let small = tail_log(&log, 2, 1024);
    assert!(small.exists);
    assert!(!small.truncated_by_bytes);
    assert_eq!(small.lines, vec!["line3", "line4"]);

    // Large file exceeding byte cap: seeks from tail and drops the partial leading line.
    let mut big = String::new();
    for i in 0..200 {
        big.push_str(&format!("entry-{i:04}-payload-0123456789\n"));
    }
    std::fs::write(&log, &big).unwrap();
    let capped = tail_log(&log, 500, 512);
    assert!(capped.truncated_by_bytes);
    assert_eq!(
        capped.lines.last().unwrap(),
        "entry-0199-payload-0123456789"
    );
    assert!(
        capped.lines.first().unwrap().starts_with("entry-"),
        "partial leading line should be dropped: {:?}",
        capped.lines.first()
    );

    // Single line longer than the byte cap is still preserved instead of yielding empty.
    std::fs::write(&log, "x".repeat(1024)).unwrap();
    let one_long = tail_log(&log, 10, 256);
    assert!(one_long.truncated_by_bytes);
    assert_eq!(one_long.lines.len(), 1);
    assert_eq!(one_long.lines[0].len(), 256);
}

#[test]
fn diagnostic_dump_includes_toolchains_config_log_and_excludes_secrets() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("farm")).unwrap();
    std::fs::create_dir_all(d.path().join("logs")).unwrap();
    // Plant recognizable secret values in every secret file that --dump must NEVER read.
    std::fs::write(d.path().join("farm/ca.key"), "SECRET_CA_KEY_VALUE").unwrap();
    std::fs::write(d.path().join("node.key"), "SECRET_NODE_KEY_VALUE").unwrap();
    std::fs::write(d.path().join("blob.key"), "SECRET_BLOB_KEY_VALUE").unwrap();
    std::fs::write(d.path().join("cache.key"), "SECRET_CACHE_KEY_VALUE").unwrap();
    std::fs::write(d.path().join("ipc.token"), "SECRET_IPC_TOKEN_VALUE").unwrap();
    std::fs::write(d.path().join("farm/invites.toml"), "SECRET_INVITE_TOKEN").unwrap();
    std::fs::write(d.path().join("farm/ca.crt"), b"dummy-ca-cert-der").unwrap();
    std::fs::write(d.path().join("node.id"), "0123456789abcdef0123456789abcdef").unwrap();
    std::fs::write(
        d.path().join("config.toml"),
        "prefer_remote = true\nlocal_slots = 4\nforward_env = [\"MY_SAFE_VAR\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.path().join("env_forward.toml"),
        "my_crate = [\"UNFORWARDED_VAR\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.path().join("logs/node.log"),
        "2026-11-23 INFO node started\n2026-11-23 INFO job fell back\n",
    )
    .unwrap();

    let mut dump = gather_dump(d.path(), 50).unwrap();
    // Inject a live NodeView with mismatched toolchains to verify compatibility reporting.
    let mut local_st = st("FOCALOR");
    local_st.toolchains = vec![crate::proto::ToolchainId {
        release: "1.100.0".into(),
        commit_hash: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        commit_date: "2026-11-09".into(),
        host: "x86_64-pc-windows-msvc".into(),
    }];
    local_st.targets = vec![vec!["x86_64-pc-windows-msvc".into()]];

    let mut peer_st = st("DESKTOP-PC");
    peer_st.toolchains = vec![crate::proto::ToolchainId {
        release: "1.99.0".into(),
        commit_hash: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        commit_date: "2026-10-01".into(),
        host: "x86_64-pc-windows-msvc".into(),
    }];
    peer_st.targets = vec![vec!["x86_64-pc-windows-msvc".into()]];

    dump.facts.node = Some(NodeView {
        local: local_st,
        peers: vec![(
            PeerInfo {
                node_id: NodeId([2; 16]),
                node_name: "DESKTOP-PC".into(),
                addrs: vec!["192.168.1.20:47070".into()],
                last_seen: 1000,
            },
            Some(peer_st),
        )],
        counters: vec![("local.NoPeer".into(), 7), ("remote_ok".into(), 0)],
    });

    let text = render_dump(&dump);
    assert!(text.contains("=== crabfarm diagnostic dump"), "{text}");
    assert!(text.contains("prefer_remote = true"), "{text}");
    assert!(text.contains("MY_SAFE_VAR"), "{text}");
    assert!(text.contains("UNFORWARDED_VAR"), "{text}");
    assert!(text.contains("0 of 1 local toolchain(s) match"), "{text}");
    assert!(text.contains("local.NoPeer = 7"), "{text}");
    assert!(text.contains("INFO job fell back"), "{text}");
    for forbidden in [
        "SECRET_CA_KEY_VALUE",
        "SECRET_NODE_KEY_VALUE",
        "SECRET_BLOB_KEY_VALUE",
        "SECRET_CACHE_KEY_VALUE",
        "SECRET_IPC_TOKEN_VALUE",
        "SECRET_INVITE_TOKEN",
    ] {
        assert!(!text.contains(forbidden), "dump leaked secret {forbidden}!");
    }
}
