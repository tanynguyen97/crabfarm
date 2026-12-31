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
            && r.contains("fresh Cargo outputs")
            && r.contains("eviction")
            && r.contains("artifact path in node.log"),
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
        // The bounded walk finds nested libraries, but prunes these trees.
        for location in ["build/example-hash/out", "incremental/example/unit-hash"] {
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

fn write_scan_file(root: &Path, relative: &str, contents: &[u8]) -> PathBuf {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, contents).unwrap();
    path
}

#[test]
fn library_scan_walks_profiles_and_nested_outputs_without_layout_markers() {
    let d = tempfile::tempdir().unwrap();
    let target = d.path().join("target");
    let mut graph = crate::depgraph::DepGraph::default();
    for profile in [
        "debug",
        "release",
        "custom-profile",
        "aarch64-unknown-linux-gnu/custom-profile",
    ] {
        for location in [
            "",
            "examples/nested/deps",
            "unit-output/nested",
            "build/example/unit-hash/out/generated",
        ] {
            let dir = target.join(profile).join(location);
            let recorded = write_scan_file(&dir, "librecorded.rmeta", b"library");
            let changed = write_scan_file(&dir, "libchanged.rlib", b"library");
            write_scan_file(&dir, "libunknown.rlib", b"library");
            let cp = |p: &Path| crate::proto::ClientPath::from_local(p, Path::new(".")).unwrap();
            graph.record(&[cp(&recorded), cp(&changed)], &[]);
            std::fs::write(&changed, b"rebuilt elsewhere").unwrap();
        }
    }
    let libs = scan_libs(&target, &graph);
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (48, 16, 16),
        "{libs:?}"
    );

    // A custom profile consisting only of direct libraries needs no marker directory.
    let profile = d.path().join("standalone-profile");
    write_scan_file(&profile, "libdirect.rlib", b"library");
    let libs = scan_libs(&profile, &graph);
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (1, 1, 0),
        "{libs:?}"
    );
}

#[test]
fn library_scan_selects_only_regular_lib_artifacts() {
    let d = tempfile::tempdir().unwrap();
    let profile = d.path().join("debug");
    for (name, contents) in [
        ("libempty.rlib", b"".as_slice()),
        ("libmetadata.rmeta", b"metadata".as_slice()),
        ("libempty.rmeta", b"".as_slice()),
        ("example.rlib", b"not a compiler library".as_slice()),
        ("example.rmeta", b"not a compiler library".as_slice()),
        ("libnative.a", b"native library".as_slice()),
        ("libmacro.dll", b"proc macro".as_slice()),
        ("libinfo.d", b"dep-info".as_slice()),
    ] {
        write_scan_file(&profile, name, contents);
    }
    std::fs::create_dir(profile.join("libdirectory.rlib")).unwrap();
    let libs = scan_libs(&profile, &crate::depgraph::DepGraph::default());
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (2, 2, 0),
        "{libs:?}"
    );
}

#[test]
fn library_scan_prunes_build_script_outputs_and_incremental_trees_at_any_depth() {
    let d = tempfile::tempdir().unwrap();
    let target = d.path().join("target");
    for profile in ["debug", "cross/custom-profile"] {
        let root = target.join(profile);
        for location in [
            "build/example-hash/out",
            "build/example-hash/out/nested/deps",
            "incremental",
            "incremental/crate/session",
            "examples/incremental",
            "build/example/unit-hash/incremental",
            "build/example/unit-hash/out/incremental",
        ] {
            write_scan_file(
                &root.join(location),
                "libexcluded.rlib",
                b"generated or cached",
            );
        }
        for location in [
            "build/example/unit-hash/out",
            "build/example/unit-hash/out/deps",
            "examples/build/example-hash/outside",
            "out",
        ] {
            write_scan_file(&root.join(location), "libincluded.rlib", b"library");
        }
        // A nested build-script-shaped output is excluded as well.
        write_scan_file(
            &root,
            "examples/build/example-hash/out/libexcluded.rlib",
            b"generated",
        );
    }
    let libs = scan_libs(&target, &crate::depgraph::DepGraph::default());
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (8, 8, 0),
        "{libs:?}"
    );
}

#[test]
fn library_scan_stops_at_eight_directory_levels() {
    let d = tempfile::tempdir().unwrap();
    let target = d.path().join("target");
    let boundary = target.join("debug/one/two/three/four/five/six/seven");
    write_scan_file(&boundary, "libboundary.rlib", b"library");
    write_scan_file(
        &boundary,
        "deeper/libexcluded.rlib",
        b"beyond the depth bound",
    );
    let libs = scan_libs(&target, &crate::depgraph::DepGraph::default());
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (1, 1, 0),
        "{libs:?}"
    );
}

#[test]
fn library_scan_bounds_entries_in_wide_directories() {
    let d = tempfile::tempdir().unwrap();
    for index in 0..12 {
        write_scan_file(d.path(), &format!("lib{index}.rlib"), b"library");
    }
    assert!(gather::library_paths(d.path(), 0).is_empty());
    assert_eq!(gather::library_paths(d.path(), 5).len(), 5);
    assert_eq!(gather::library_paths(d.path(), 12).len(), 12);

    // Non-candidates and directories consume the same global budget.
    let nested = d.path().join("nested");
    for index in 0..12 {
        write_scan_file(&nested, &format!("lib{index}.rlib"), b"library");
    }
    assert_eq!(gather::library_paths(&nested, 5).len(), 5);
    let only_child = d.path().join("only-child");
    write_scan_file(&only_child, "child/libhidden.rlib", b"library");
    assert!(gather::library_paths(&only_child, 1).is_empty());
    assert_eq!(gather::library_paths(&only_child, 2).len(), 1);
    let non_library = d.path().join("non-library");
    write_scan_file(&non_library, "not-a-library.txt", b"ignored");
    assert!(gather::library_paths(&non_library, 1).is_empty());
}

#[cfg(any(unix, windows))]
#[test]
fn library_scan_skips_file_directory_and_root_symlinks() {
    let d = tempfile::tempdir().unwrap();
    let target = d.path().join("target");
    let profile = target.join("debug");
    let file = write_scan_file(&profile, "deps/libreal.rlib", b"library");
    let external = d.path().join("external");
    write_scan_file(&external, "liboutside.rlib", b"outside the scan");
    #[cfg(unix)]
    let file_link = std::os::unix::fs::symlink;
    #[cfg(windows)]
    let file_link = std::os::windows::fs::symlink_file;
    #[cfg(unix)]
    let dir_link = std::os::unix::fs::symlink;
    #[cfg(windows)]
    let dir_link = std::os::windows::fs::symlink_dir;
    if let Err(error) = file_link(&file, profile.join("libalias.rlib")) {
        #[cfg(windows)]
        if error.kind() == std::io::ErrorKind::PermissionDenied
            || error.raw_os_error() == Some(1314)
        {
            eprintln!("symlinks unavailable: {error}");
            return;
        }
        panic!("cannot create file symlink: {error}");
    }
    dir_link(&external, profile.join("examples")).unwrap();
    dir_link(&profile, target.join("linked-profile")).unwrap();
    dir_link(&target, profile.join("deps/cycle")).unwrap();
    file_link(&d.path().join("missing"), profile.join("libbroken.rmeta")).unwrap();
    let graph = crate::depgraph::DepGraph::default();
    let libs = scan_libs(&target, &graph);
    assert_eq!(
        (libs.total, libs.unrecorded, libs.changed),
        (1, 1, 0),
        "{libs:?}"
    );
    let libs = scan_libs(&target.join("linked-profile"), &graph);
    assert_eq!(
        libs.total, 0,
        "a symlink scan root must be skipped: {libs:?}"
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
        coordinator: None,
        approval: Default::default(),
        remote_capable: false,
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

fn mac_with_windows_peer() -> Facts {
    let mut facts = healthy();
    facts.macos = Some(MacSetup::default());
    let node = facts.node.as_mut().unwrap();
    node.local.host_triple = "aarch64-apple-darwin".into();
    let compiler = crate::proto::ToolchainId {
        release: "1.100.0".into(),
        commit_hash: "a".repeat(40),
        commit_date: "2026-11-10".into(),
        host: node.local.host_triple.clone(),
    };
    node.local.toolchains = vec![compiler.clone()];
    node.local.targets = vec![vec!["x86_64-pc-windows-msvc".into()]];
    let peer = node.peers[0].1.as_mut().unwrap();
    peer.toolchains = vec![crate::proto::ToolchainId {
        host: peer.host_triple.clone(),
        ..compiler
    }];
    peer.targets = vec![vec!["x86_64-pc-windows-msvc".into()]];
    facts
}

#[test]
fn macos_worker_does_not_require_optional_windows_link_tools() {
    let facts = mac_with_windows_peer();
    let findings = diagnose(&facts);
    let rendered = render(&findings);
    assert!(worst(&findings) <= Level::Note, "{rendered}");
    assert!(
        rendered.contains("can serve x86_64-pc-windows-msvc"),
        "{rendered}"
    );
    assert!(
        rendered.contains("LLVM, LLD and cargo-xwin are not required for serving"),
        "{rendered}"
    );
    for tool in ["clang-cl", "lld-link", "llvm-rc", "cargo-xwin"] {
        assert!(rendered.contains(tool), "{tool}: {rendered}");
    }
    assert!(rendered.contains("brew install llvm lld"), "{rendered}");
    assert!(
        rendered.contains("cargo install cargo-xwin --locked"),
        "{rendered}"
    );
    assert!(rendered.contains("docs/MACOS.md"), "{rendered}");
    assert!(findings.iter().all(|finding| finding.fix.is_none()));
}

#[test]
fn macos_worker_requires_target_on_the_matching_compiler() {
    let mut facts = mac_with_windows_peer();
    let node = facts.node.as_mut().unwrap();
    let mut other = node.local.toolchains[0].clone();
    other.commit_hash = "b".repeat(40);
    node.local.toolchains.push(other);
    node.local.targets = vec![
        vec!["aarch64-apple-darwin".into()],
        vec!["x86_64-pc-windows-msvc".into()],
    ];
    let rendered = render(&diagnose(&facts));
    assert!(
        !rendered.contains("can serve x86_64-pc-windows-msvc"),
        "{rendered}"
    );
    assert!(
        rendered.contains(
            "rustup target add --toolchain 1.100.0-aarch64-apple-darwin x86_64-pc-windows-msvc"
        ),
        "{rendered}"
    );
    facts.node.as_mut().unwrap().local.toolchains[0].commit_hash = "c".repeat(40);
    let rendered = render(&diagnose(&facts));
    assert!(
        rendered.contains("No matching Rust release and commit"),
        "{rendered}"
    );
    assert!(
        !rendered.contains("can serve x86_64-pc-windows-msvc"),
        "{rendered}"
    );
}

#[test]
fn macos_cross_link_discovery_does_not_claim_a_verified_build() {
    let mut facts = mac_with_windows_peer();
    let tools = MacSetup::gather(|name| name != "lld-link");
    facts.macos = Some(tools);
    let rendered = render(&diagnose(&facts));
    assert!(
        rendered.contains("missing from PATH: lld-link."),
        "{rendered}"
    );
    assert!(
        !rendered.contains("missing from PATH: clang-cl"),
        "{rendered}"
    );
    facts.macos.as_mut().unwrap().lld_link = true;
    let findings = diagnose(&facts);
    let rendered = render(&findings);
    assert!(rendered.contains("found on PATH"), "{rendered}");
    assert!(
        rendered.contains("crabfarm cargo xwin build --release --target x86_64-pc-windows-msvc"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Final linking and test execution stay on the submitting machine"),
        "{rendered}"
    );
    assert!(rendered.contains("CRT/SDK"), "{rendered}");
    assert!(findings.iter().all(|finding| finding.fix.is_none()));
}

#[test]
fn macos_worker_without_node_status_reports_unknown_instead_of_missing_target() {
    let mut facts = mac_with_windows_peer();
    facts.node = None;
    let rendered = render(&diagnose(&facts));
    assert!(
        rendered.contains("Cannot check advertised Rust compilers and targets"),
        "{rendered}"
    );
    assert!(
        !rendered.contains("rustup target add --toolchain"),
        "{rendered}"
    );
    facts.node = mac_with_windows_peer().node;
    facts.node.as_mut().unwrap().peers[0].1 = None;
    let rendered = render(&diagnose(&facts));
    assert!(
        rendered.contains("No online Windows x64 peer"),
        "{rendered}"
    );
    assert!(
        !rendered.contains("can serve x86_64-pc-windows-msvc"),
        "{rendered}"
    );
}

#[test]
fn nodejs_repo_esbuild_discovery_inspection_and_diagnosis() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("js-repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(discover_repo_esbuild(&repo).is_none());

    std::fs::write(repo.join("package.json"), "{}").unwrap();
    let rel = super::esbuild::candidate_relatives()[0];
    let bin = repo.join(rel);
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"fake").unwrap();

    let found = discover_repo_esbuild(&repo).unwrap();
    assert_eq!(found, std::path::absolute(&bin).unwrap());

    let mut cfg = config::Config::default();
    assert_eq!(
        inspect_repo_esbuild(&cfg, &repo),
        Some(RepoEsbuildStatus::Unpinned {
            path: found.clone()
        })
    );
    let mut facts = healthy();
    facts.esbuild_status = inspect_repo_esbuild(&cfg, &repo);
    let findings = diagnose(&facts);
    assert!(findings.iter().any(|f| {
        f.level == Level::Warn
            && f.text.contains("not pinned yet")
            && f.hint
                .as_deref()
                .is_some_and(|h| h.contains("Set up & repair"))
    }));

    cfg.esbuild_tools.push(config::EsbuildToolConfig {
        path: found,
        version: "0.28.2".into(),
        blake3: "0".repeat(64),
    });
    assert_eq!(
        inspect_repo_esbuild(&cfg, &repo),
        Some(RepoEsbuildStatus::Pinned {
            version: "0.28.2".into()
        })
    );
    facts.esbuild_status = inspect_repo_esbuild(&cfg, &repo);
    let findings = diagnose(&facts);
    assert!(
        findings
            .iter()
            .any(|f| f.level == Level::Ok && f.text.contains("0.28.2"))
    );
}
