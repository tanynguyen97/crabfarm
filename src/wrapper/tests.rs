use super::*;

#[test]
fn repo_name_uses_main_checkout_for_linked_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let common = dir.path().join("claude-code-mux/.git");
    let metadata = common.join("worktrees/temporary-branch");
    let checkout = dir.path().join("temporary-branch");
    let member = checkout.join("crates/example");
    std::fs::create_dir_all(&metadata).unwrap();
    std::fs::create_dir_all(&member).unwrap();
    std::fs::write(metadata.join("commondir"), "../..\n").unwrap();
    std::fs::write(
        checkout.join(".git"),
        "gitdir: ../claude-code-mux/.git/worktrees/temporary-branch\n",
    )
    .unwrap();
    std::fs::write(checkout.join("Cargo.toml"), "[workspace]\n").unwrap();
    assert_eq!(
        crabfarm_platform::repository::repo_name_for(&member).as_deref(),
        Some("claude-code-mux")
    );

    let cargo_home = dir.path().join("cargo-home");
    let dependency = cargo_home.join("registry/src/mirror/ureq-3.5.2");
    let output = checkout.join("target/debug/deps");
    assert_eq!(
        repository::resolve(&dependency, Some(&output), Some(&cargo_home)).as_deref(),
        Some("claude-code-mux")
    );
    assert_eq!(
        repository::resolve(&dependency, None, Some(&cargo_home)),
        None
    );
}

#[test]
fn repo_name_follows_build_output_not_external_dependency_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let build = dir.path().join("crabfarm");
    let dependency = dir.path().join("external-library");
    for root in [&build, &dependency] {
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
    }
    let output = build.join("target/debug/build/dependency/hash/out");
    assert_eq!(
        repository::resolve(&dependency, Some(&output), None).as_deref(),
        Some("crabfarm")
    );
    assert_eq!(
        repository::out_dir_arg(&[format!("--out-dir={}", output.display())]),
        Some(output.as_path())
    );
}

#[test]
fn adaptive_reason_tracks_real_classifier_rejections() {
    let opts = ClassifyOptions {
        host_triple: "x86_64-pc-windows-msvc",
        cwd: Path::new(r"C:\project"),
        style: crate::proto::PathStyle::Windows,
        strip_incremental: false,
    };
    for (flags, expected) in [
        (
            "--crate-type lib -C incremental=C:/target/inc",
            LocalReason::Incremental,
        ),
        ("--crate-type lib --test", LocalReason::TestHarness),
        ("--crate-type bin", LocalReason::Linking),
        (
            "--crate-type lib -C target-cpu=native",
            LocalReason::NativeCpu,
        ),
        (
            "--crate-type lib --target=C:/custom.json",
            LocalReason::CustomTarget,
        ),
        (
            "--crate-type lib -Z unstable-options",
            LocalReason::UnsupportedInvocation,
        ),
    ] {
        let args = format!("--crate-name test src/lib.rs --out-dir C:/target {flags}")
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let Err(rejection) = rustc_args::classify_typed(&args, &opts) else {
            panic!("expected local classification");
        };
        assert_eq!(rejection.reason, expected);
    }
}

fn v(s: &str) -> String {
    s.to_string()
}

/// CF-25: `forward_env` names match the environment the way the OS does:
/// case-insensitively on Windows, exactly elsewhere.
#[test]
fn forward_env_names_follow_the_case_rules_of_the_os() {
    let extra = vec!["My_Var".to_string()];
    assert!(is_forwarded("My_Var", &extra));
    assert_eq!(is_forwarded("MY_VAR", &extra), cfg!(windows));
    assert_eq!(is_forwarded("my_var", &extra), cfg!(windows));
}

#[test]
fn a_local_rerun_does_not_repeat_notices_cargo_already_saw() {
    let mut skip = HashSet::new();
    skip.insert(notice_key(r"C:\t\deps\libx-1.rmeta", "metadata"));
    // Same file, spelled with the other separator by the rewriter.
    assert!(is_skipped_notice(
        r#"{"artifact":"C:/t/deps/libx-1.rmeta","emit":"metadata"}"#,
        &skip
    ));
    // The rlib was never announced, and diagnostics are untouched.
    assert!(!is_skipped_notice(
        r#"{"artifact":"C:/t/deps/libx-1.rlib","emit":"link"}"#,
        &skip
    ));
    assert!(!is_skipped_notice("warning: unused", &skip));
}

#[test]
fn forwarding_follows_the_design_list() {
    let extra = vec![v("MY_TOKEN_FREE")];
    for n in [
        "CARGO_PKG_NAME",
        "CARGO_PKG_VERSION_MAJOR",
        "CARGO",
        "CARGO_MANIFEST_DIR",
        "CARGO_MANIFEST_PATH",
        "CARGO_MANIFEST_LINKS",
        "CARGO_CRATE_NAME",
        "CARGO_BIN_NAME",
        "CARGO_PRIMARY_PACKAGE",
        "CARGO_TARGET_TMPDIR",
        "CARGO_RUSTC_CURRENT_DIR",
        "CARGO_BIN_EXE_tool",
        "CARGO_CFG_TARGET_OS",
        "OUT_DIR",
        "RUSTC_BOOTSTRAP",
        "MY_TOKEN_FREE",
        // CF-28: rustc reads these for Apple targets; they are in the cache key.
        "MACOSX_DEPLOYMENT_TARGET",
        "IPHONEOS_DEPLOYMENT_TARGET",
        "TVOS_DEPLOYMENT_TARGET",
        "WATCHOS_DEPLOYMENT_TARGET",
        "XROS_DEPLOYMENT_TARGET",
    ] {
        assert!(is_forwarded(n, &extra), "{n} must be forwarded");
    }
    for n in [
        "PATH",
        "HOME",
        "SystemRoot",
        "RUSTFLAGS",
        "CARGO_MAKEFLAGS",
        "USERPROFILE",
        // Credentials and settings of cargo itself (CF-18).
        "CARGO_REGISTRY_TOKEN",
        "CARGO_REGISTRIES_PRIVATE_TOKEN",
        "CARGO_HOME",
        "CARGO_NET_GIT_FETCH_WITH_CLI",
        "CARGO_PKG_SECRET",
        "CARGO_CFG_",
        "GITHUB_TOKEN",
        // Build-script variables that cargo does not pass to rustc.
        "DEP_FOO_ROOT",
        "TARGET",
        "HOST",
        "PROFILE",
        "NUM_JOBS",
        "OPT_LEVEL",
        "DEBUG",
    ] {
        assert!(!is_forwarded(n, &extra), "{n} must not be forwarded");
    }
}

/// CF-18, the first leak: every `CARGO_*` variable used to be forwarded.
#[test]
fn registry_credentials_never_enter_the_forwarded_environment() {
    let vars = vec![
        (v("CARGO_REGISTRY_TOKEN"), v("secret-1")),
        (v("CARGO_REGISTRIES_MY_TOKEN"), v("secret-2")),
        (v("GITHUB_TOKEN"), v("secret-3")),
        (v("CARGO_PKG_NAME"), v("x")),
    ];
    let env = forwarded_env(vars.into_iter(), &[]);
    let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, vec!["CARGO_PKG_NAME"]);
}

#[test]
fn a_recorded_name_blocks_the_crate_only_while_it_is_set_and_not_forwarded() {
    let d = tempfile::tempdir().unwrap();
    crate::envlearn::remember(d.path(), "krate", &[v("MY_VAR")]).unwrap();
    let none: HashSet<String> = HashSet::new();
    let set = |n: &str| n == "MY_VAR";
    assert_eq!(
        blocked_env(d.path(), "krate", &none, set),
        vec![v("MY_VAR")]
    );
    // Not set here: nothing to go wrong on the peer.
    assert!(blocked_env(d.path(), "krate", &none, |_| false).is_empty());
    // The user forwards it: the peer gets it, so the crate may go remote.
    let fwd: HashSet<String> = [v("MY_VAR")].into_iter().collect();
    assert!(blocked_env(d.path(), "krate", &fwd, set).is_empty());
    assert!(blocked_env(d.path(), "other", &none, set).is_empty());
}

#[test]
fn only_rustc_runs_remotely() {
    assert!(is_plain_rustc("rustc"));
    // A drive-letter path is a path only on Windows.
    #[cfg(windows)]
    assert!(is_plain_rustc(
        r"C:\Users\me\.rustup\toolchains\stable\bin\rustc.exe"
    ));
    assert!(is_plain_rustc("/usr/bin/rustc"));
    for p in [
        "clippy-driver",
        r"C:\x\clippy-driver.exe",
        "/x/rustdoc",
        "rustc-wrapper",
        "cargo-clippy",
        "miri",
    ] {
        assert!(!is_plain_rustc(p), "{p}");
    }
}

#[test]
fn configured_names_that_would_change_the_peer_are_not_forwarded() {
    let extra = vec![v("PATH"), v("LD_PRELOAD"), v("RUSTC_WRAPPER"), v("MY_FLAG")];
    let vars = vec![
        (v("PATH"), v("p")),
        (v("LD_PRELOAD"), v("l")),
        (v("RUSTC_WRAPPER"), v("w")),
        (v("MY_FLAG"), v("1")),
        (v("RUSTC_BOOTSTRAP"), v("1")),
    ];
    let env = forwarded_env(vars.into_iter(), &extra);
    let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, vec!["MY_FLAG", "RUSTC_BOOTSTRAP"]);
}

#[test]
fn path_variables_become_client_paths() {
    let dir = std::env::temp_dir();
    let d = dir.to_string_lossy().into_owned();
    let vars = vec![
        (v("OUT_DIR"), d.clone()),
        (v("CARGO_PKG_NAME"), v("x")),
        (v("CARGO_MANIFEST_DIR"), v("relative/not/absolute")),
        (v("PATH"), v("ignored")),
    ];
    let env = forwarded_env(vars.into_iter(), &[]);
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert!(matches!(get("OUT_DIR"), Some(EnvValue::Path(_))));
    assert_eq!(get("CARGO_PKG_NAME"), Some(EnvValue::Plain(v("x"))));
    assert_eq!(
        get("CARGO_MANIFEST_DIR"),
        Some(EnvValue::Plain(v("relative/not/absolute")))
    );
    assert_eq!(get("PATH"), None);
}

#[test]
fn extra_filename_spellings() {
    let a = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        extra_filename(&a(&["-C", "extra-filename=-abc", "x.rs"])),
        "-abc"
    );
    assert_eq!(extra_filename(&a(&["-Cextra-filename=-def"])), "-def");
    assert_eq!(
        extra_filename(&a(&["--codegen", "extra-filename=-g"])),
        "-g"
    );
    assert_eq!(extra_filename(&a(&["--codegen=extra-filename=-h"])), "-h");
    assert_eq!(extra_filename(&a(&["-C", "opt-level=3"])), "");
}

#[test]
fn build_script_output_names_both_syntaxes() {
    let out = "\
cargo:rerun-if-changed=build.rs\n\
cargo:rustc-env=CF_BUILT=yes\n\
cargo::rustc-env=CF_NEW=a=b\n\
cargo:rustc-cfg=foo\n\
cargo:rustc-env=CF_BUILT=again\r\n\
cargo::rustc-env=CF_CRLF=1\r\n";
    assert_eq!(
        parse_build_env_names(out),
        vec![v("CF_BUILT"), v("CF_NEW"), v("CF_CRLF")]
    );
}

#[test]
fn build_script_output_malformed_lines_are_ignored() {
    let out = "\
cargo:rustc-env=NOVALUE\n\
cargo:rustc-env==x\n\
cargo:rustc-env=1BAD=x\n\
cargo:rustc-env=A-B=x\n\
cargo:rustc-env=PATH=/evil\n\
cargo:rustc-env=RUSTC_WRAPPER=x\n\
cargo:rustc-env=CARGO_HOME=x\n\
cargo:rustc-env=LD_PRELOAD=x\n\
\x20cargo:rustc-env=INDENTED=x\n\
cargo:rustc-envFOO=x\n\
cargo:rustc-cdylib-link-arg=X=1\n\
cargo:warning=rustc-env=W=1\n\
cargo:rustc-env=OK_NAME=\n";
    assert_eq!(parse_build_env_names(out), vec![v("OK_NAME")]);
}

#[test]
fn build_script_output_caps_names() {
    let long = "A".repeat(crate::guard::MAX_BUILD_ENV_NAME + 1);
    let fits = "B".repeat(crate::guard::MAX_BUILD_ENV_NAME);
    let mut out = format!("cargo:rustc-env={long}=x\ncargo:rustc-env={fits}=x\n");
    for i in 0..200 {
        out.push_str(&format!("cargo:rustc-env=V{i}=x\n"));
    }
    let names = parse_build_env_names(&out);
    assert_eq!(names.len(), crate::guard::MAX_BUILD_ENV);
    assert_eq!(names[0], fits);
    assert!(!names.contains(&long));
}

#[test]
fn build_script_output_is_found_in_both_cargo_layouts() {
    let t = tempfile::tempdir().unwrap();
    // Current layout: <build>/<pkg>/<hash>/out with run/stdout.
    let unit = t.path().join("pkg").join("abc123");
    std::fs::create_dir_all(unit.join("out")).unwrap();
    std::fs::create_dir_all(unit.join("run")).unwrap();
    assert_eq!(build_script_output_file(&unit.join("out")), None);
    std::fs::write(unit.join("run").join("stdout"), "cargo:rustc-env=NEW_L=1\n").unwrap();
    assert_eq!(
        build_script_output_file(&unit.join("out")),
        Some(unit.join("run").join("stdout"))
    );
    assert_eq!(
        build_env_names_from_out_dir(&unit.join("out")),
        Some(vec![v("NEW_L")])
    );
    // Older layout: <build>/<pkg>-<hash>/out with `output`.
    let old = t.path().join("pkg-def456");
    std::fs::create_dir_all(old.join("out")).unwrap();
    assert_eq!(build_script_output_file(&old.join("out")), None);
    std::fs::write(old.join("output"), "cargo:rustc-env=OLD_L=1\n").unwrap();
    assert_eq!(
        build_script_output_file(&old.join("out")),
        Some(old.join("output"))
    );
    assert_eq!(
        build_env_names_from_out_dir(&old.join("out")),
        Some(vec![v("OLD_L")])
    );
    // An OUT_DIR of any other shape is not guessed at.
    assert_eq!(build_script_output_file(&unit), None);
    assert_eq!(build_script_output_file(&t.path().join("elsewhere")), None);
}

#[test]
fn env_dependencies_need_a_local_value_and_no_forwarding() {
    let d = "x.rs: y.rs\n# env-dep:FOO\n# env-dep:BAR=1\n# env-dep:CARGO_PKG_NAME=x\n";
    let forwarded: HashSet<String> = ["CARGO_PKG_NAME".to_string()].into_iter().collect();
    let set = |n: &str| n == "FOO" || n == "CARGO_PKG_NAME";
    assert_eq!(missing_env_deps(d, &forwarded, set), vec![v("FOO")]);
}

/// CF-28: a local run may enter the compile cache only when the dep-info
/// shows that no variable outside the job's environment was read. A result
/// compiled with `FOO=1` must not be served to a build without it.
#[test]
fn a_local_run_that_read_an_unforwarded_variable_is_not_cacheable() {
    let d = tempfile::tempdir().unwrap();
    let dep = d.path().join("x.d");
    std::fs::write(&dep, "x.rmeta: a.rs\n\na.rs:\n\n# env-dep:FOO=1\n").unwrap();
    let none = HashSet::new();
    let fwd: HashSet<String> = ["FOO".to_string()].into();
    // FOO is set and not part of the job: not cacheable (and recorded).
    assert!(!learn_env_deps_with(d.path(), "x", &dep, &none, |n| n == "FOO"));
    // FOO is not set here: what was compiled is what any build without it gets.
    assert!(learn_env_deps_with(d.path(), "x", &dep, &none, |_| false));
    // FOO travels with the job, so it is in the cache key.
    assert!(learn_env_deps_with(d.path(), "x", &dep, &fwd, |n| n == "FOO"));
    // No dep-info at all: nothing to judge by.
    assert!(!learn_env_deps_with(
        d.path(),
        "x",
        &d.path().join("missing.d"),
        &none,
        |_| false
    ));
}

/// CF-28: what rustc prints is passed on line by line AND kept; a notice
/// cargo already saw is kept but not passed on again; text that is not
/// valid UTF-8 makes the run uncacheable.
#[test]
fn the_tee_keeps_every_line_and_flags_what_cannot_be_replayed() {
    let tee = |input: &[u8], skip: &HashSet<(String, String)>| {
        let t = std::sync::Mutex::new(Tee {
            lines: Vec::new(),
            bytes: 0,
            valid: true,
        });
        pump(std::io::BufReader::new(input), false, skip, &t);
        t.into_inner().unwrap()
    };
    let notice = r#"{"artifact":"C:\\o\\libx-1.rmeta","emit":"metadata"}"#;
    let input = format!("warning: a\r\n{notice}\nlast without newline");
    let mut skip = HashSet::new();
    skip.insert(notice_key(r"C:\o\libx-1.rmeta", "metadata"));
    let t = tee(input.as_bytes(), &skip);
    assert!(t.valid);
    assert_eq!(
        t.lines,
        vec![
            (false, "warning: a".to_string()),
            (false, notice.to_string()),
            (false, "last without newline".to_string())
        ]
    );
    assert!(!tee(b"ok\n\xff\xfe\n", &HashSet::new()).valid);
}

#[test]
fn dependency_checks_respect_platform_environment_name_identity() {
    let forwarded = HashSet::from(["CF_INPUT".to_owned()]);
    let missing = missing_env_deps("# env-dep:cf_input", &forwarded, |_| true);
    if cfg!(windows) {
        assert!(missing.is_empty());
    } else {
        assert_eq!(missing, ["cf_input"]);
    }
}

#[test]
fn environment_proof_uses_the_explicit_dep_info_destination() {
    use crate::rustc_args::{ClassifyOptions, classify_typed};
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let style = crate::paths::host_style();
    let args = [
        "a.rs",
        "--crate-name=x",
        "--crate-type=lib",
        "--out-dir=out",
        "--emit=link,dep-info=custom.d",
    ]
    .map(str::to_owned);
    let candidate = classify_typed(
        &args,
        &ClassifyOptions {
            cwd,
            style,
            host_triple: "fixture",
            strip_incremental: false,
        },
    )
    .unwrap();
    assert_eq!(
        super::environment::dep_info_file(&candidate),
        Some(cwd.join("custom.d"))
    );
}
