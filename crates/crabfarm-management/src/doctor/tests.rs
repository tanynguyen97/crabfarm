use super::*;
use crate::proto::NodeId;

pub(super) fn st(name: &str) -> Status {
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

pub(super) fn healthy() -> Facts {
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
        r.contains("123 of 300 libraries")
            && r.contains("lack a current crabfarm dependency record")
            && r.contains("changed since being recorded (3 of them)")
            && r.contains("cargo clean"),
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

#[test]
fn library_scan_covers_cargo_unit_outputs_without_a_deps_directory() {
    let d = tempfile::tempdir().unwrap();
    let target = d.path().join("target");
    let mut graph = crate::depgraph::DepGraph::default();
    let cp = |p: &Path| crate::proto::ClientPath::from_local(p, Path::new(".")).unwrap();
    for profile in [
        "debug",
        "x86_64-unknown-linux-gnu/release",
        "custom-profile",
    ] {
        let out = target.join(profile).join("build/example/unit-hash/out");
        std::fs::create_dir_all(&out).unwrap();
        let recorded = out.join("librecorded-1.rmeta");
        let changed = out.join("libchanged-2.rlib");
        let unknown = out.join("libunknown-3.rmeta");
        for path in [&recorded, &changed, &unknown] {
            std::fs::write(path, b"library").unwrap();
        }
        graph.record(&[cp(&recorded), cp(&changed)], &[]);
        std::fs::write(&changed, b"rebuilt elsewhere").unwrap();
        std::fs::write(out.join("libtest-4.rmeta"), b"").unwrap();
        std::fs::write(out.join("example.d"), b"dep-info").unwrap();
        // Build-script outputs are not compiler artifact directories.
        let generated = target.join(profile).join("build/example-hash/out");
        std::fs::create_dir_all(&generated).unwrap();
        std::fs::write(generated.join("libgenerated.rlib"), b"generated").unwrap();
    }
    let libs = scan_libs(&target, &graph);
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (9, 3, 3),
        "{libs:?}"
    );

    // Both layouts may coexist during a toolchain upgrade.
    for profile in [
        "debug",
        "x86_64-unknown-linux-gnu/release",
        "custom-profile",
    ] {
        let deps = target.join(profile).join("deps");
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(deps.join("liblegacy-5.rlib"), b"legacy").unwrap();
    }
    let libs = scan_libs(&target, &graph);
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (12, 6, 3),
        "{libs:?}"
    );
}

#[test]
fn library_scan_covers_additional_profile_and_unit_artifact_locations() {
    let d = tempfile::tempdir().unwrap();
    let target = d.path().join("target");
    let mut graph = crate::depgraph::DepGraph::default();
    let cp = |p: &Path| crate::proto::ClientPath::from_local(p, Path::new(".")).unwrap();
    for profile in [
        "debug",
        "x86_64-unknown-linux-gnu/release",
        "custom-profile",
    ] {
        for location in [
            "",
            "examples",
            "examples/deps",
            "build/example/unit-hash",
            "build/example/unit-hash/deps",
            "build/example/unit-hash/out/deps",
        ] {
            let artifacts = target.join(profile).join(location);
            std::fs::create_dir_all(&artifacts).unwrap();
            let recorded = artifacts.join("librecorded-1.rmeta");
            let changed = artifacts.join("libchanged-2.rlib");
            std::fs::write(&recorded, b"library").unwrap();
            std::fs::write(&changed, b"library").unwrap();
            graph.record(&[cp(&recorded), cp(&changed)], &[]);
            std::fs::write(&changed, b"rebuilt elsewhere").unwrap();
            std::fs::write(artifacts.join("libunknown-3.rlib"), b"library").unwrap();
            std::fs::write(artifacts.join("libtest-4.rmeta"), b"").unwrap();
        }
        // Do not recursively discover arbitrary generated files or incremental caches.
        for location in [
            "build/example-hash/out",
            "build/example/unit-hash/out/generated",
            "incremental/example/unit-hash",
            "unrelated/nested",
        ] {
            let generated = target.join(profile).join(location);
            std::fs::create_dir_all(&generated).unwrap();
            std::fs::write(generated.join("libgenerated.rlib"), b"generated").unwrap();
        }
    }
    let libs = scan_libs(&target, &graph);
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (54, 18, 18),
        "{libs:?}"
    );
}

#[test]
fn library_scan_accepts_a_profile_as_its_root_without_counting_directories_twice() {
    let d = tempfile::tempdir().unwrap();
    let profile = d.path().join("custom-profile");
    for location in [
        "",
        "deps",
        "examples",
        "examples/deps",
        "build/example/unit-hash/out",
    ] {
        let artifacts = profile.join(location);
        std::fs::create_dir_all(&artifacts).unwrap();
        std::fs::write(artifacts.join("libexample-1.rlib"), b"library").unwrap();
    }
    let libs = scan_libs(&profile, &crate::depgraph::DepGraph::default());
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (5, 5, 0),
        "{libs:?}"
    );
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

fn routing(installed: bool, on_path: bool, registered: bool) -> crate::route::Status {
    crate::route::Status {
        installed,
        on_path,
        registered,
        bypassed: false,
        common_dir: None,
    }
}

#[test]
fn routing_hint_points_at_the_next_step_not_at_install_again() {
    let mut x = healthy();
    x.routing = Some(routing(true, true, false));
    let r = render(&diagnose(&x));
    assert!(
        r.contains("`crabfarm route enable` opts in the repository"),
        "{r}"
    );
    assert!(!r.contains("`crabfarm route install`, then"), "{r}");

    x.routing = Some(routing(true, true, true));
    let f = diagnose(&x);
    let r = render(&f);
    assert_eq!(worst(&f), Level::Ok, "{r}");
    assert!(
        r.contains("Cargo routing enabled for this repository"),
        "{r}"
    );
}

#[test]
fn routing_hint_separates_the_dispatcher_from_the_cli_on_path() {
    let mut x = healthy();
    x.routing = Some(routing(true, false, true));
    let r = render(&diagnose(&x));
    assert!(
        r.contains("never `crabfarm` itself") && r.contains("open a new terminal"),
        "{r}"
    );
}

#[test]
fn missing_cli_hint_names_the_dispatcher_confusion_when_routing_is_installed() {
    let mut x = healthy();
    x.on_path = None;
    x.routing = Some(routing(true, true, true));
    let r = render(&diagnose(&x));
    if cfg!(windows) {
        assert!(
            r.contains("`route install` only adds the Cargo dispatcher, not `crabfarm`"),
            "{r}"
        );
        assert!(r.contains("there is no path argument"), "{r}");
    }

    x.routing = Some(routing(false, false, false));
    let r = render(&diagnose(&x));
    assert!(!r.contains("only adds the Cargo dispatcher"), "{r}");
    assert!(r.contains("`crabfarm path add`"), "{r}");
}

#[test]
fn another_cli_install_hint_offers_the_winning_path_add() {
    let mut x = healthy();
    x.on_path = Some(PathBuf::from("C:/elsewhere/crabfarm.exe"));
    let r = render(&diagnose(&x));
    assert!(
        r.contains("The `crabfarm` on PATH is another install"),
        "{r}"
    );
    if cfg!(windows) {
        assert!(
            r.contains("moves that folder to the front of user PATH"),
            "{r}"
        );
    }
}
