//! Real dispatcher smoke test; isolated settings, no PATH/service changes or compile load.
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn output(command: &mut Command) -> std::process::Output {
    if !command.get_envs().any(|(key, _)| key == "CRABFARM_ROUTE") {
        command.env_remove("CRABFARM_ROUTE");
    }
    use std::process::Stdio;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("fixture child timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn dispatcher_routes_help_and_preserves_passthrough_without_recursion() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let home = temp.path().join("home");
    let dir = home.join("cargo-route");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let mut init = Command::new("git");
    init.arg("init").arg(&root);
    // A pre-commit hook exports repository-local Git variables. The fixture
    // must initialize its own repository, not reinitialize the caller's one.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        init.env_remove(name);
    }
    assert!(output(&mut init).status.success());
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    let cli = Path::new(env!("CARGO_BIN_EXE_crabfarm"));
    let cargo = crabfarm::route::real_cargo(&home).unwrap();
    let shim = dir.join(if cfg!(windows) { "cargo.exe" } else { "cargo" });
    std::fs::copy(cli, &shim).unwrap();
    let install = |remote_build: bool| {
        let mut metadata = serde_json::json!({"cargo": cargo, "crabfarm": cli, "home": home});
        if remote_build {
            metadata["remote_build"] = true.into();
        }
        crabfarm::secfile::write_private(
            &dir.join("install.json"),
            &serde_json::to_vec(&metadata).unwrap(),
        )
        .unwrap();
    };
    install(false);
    crabfarm::route::set_enabled(&home, &root, true).unwrap();
    let routed = output(
        Command::new(&shim)
            .current_dir(&root)
            .args(["test", "--help"]),
    );
    assert!(
        routed.status.success(),
        "{}",
        String::from_utf8_lossy(&routed.stderr)
    );
    assert!(String::from_utf8_lossy(&routed.stderr).contains("node is not running"));
    assert!(String::from_utf8_lossy(&routed.stdout).contains("Usage:"));
    let ordinary = output(Command::new(&cargo).current_dir(&root).arg("--version"));
    let passthrough = output(Command::new(&shim).current_dir(&root).arg("--version"));
    assert_eq!(ordinary.stdout, passthrough.stdout);
    assert_eq!(ordinary.status.code(), passthrough.status.code());
    let stale = output(
        Command::new(cli)
            .current_dir(&root)
            .env("CRABFARM_HOME", &home)
            .args(["route", "remote", "--peer", "builder"]),
    );
    assert!(
        !stale.status.success(),
        "legacy install metadata must not permit activation"
    );
    assert!(crabfarm::route::status(&home, &root).coordinator.is_none());
    let bypass = output(
        Command::new(&shim)
            .current_dir(&root)
            .env("CRABFARM_ROUTE", "off")
            .args(["test", "--help"]),
    );
    assert!(bypass.status.success());
    assert!(!String::from_utf8_lossy(&bypass.stderr).contains("node is not running"));
    crabfarm::route::set_enabled(&home, &root, false).unwrap();
    let disabled = output(
        Command::new(&shim)
            .current_dir(&root)
            .args(["test", "--help"]),
    );
    assert!(disabled.status.success());
    assert!(!String::from_utf8_lossy(&disabled.stderr).contains("node is not running"));
    let invalid = output(
        Command::new(&shim)
            .current_dir(&root)
            .arg("not-a-cargo-command"),
    );
    assert!(!invalid.status.success(), "Cargo errors must propagate");
    install(true);
    let remote = output(
        Command::new(cli)
            .current_dir(&root)
            .env("CRABFARM_HOME", &home)
            .args(["route", "remote", "--peer", "builder"]),
    );
    assert!(
        remote.status.success(),
        "{}",
        String::from_utf8_lossy(&remote.stderr)
    );
    for args in [
        &["run"][..],
        &["fmt"],
        &["build", "--features", "private"],
        &["test", "--", "filter"],
        &["check", "--manifest-path", "missing"],
        &["my-alias"],
    ] {
        let refused = output(Command::new(&shim).current_dir(&root).args(args));
        let reason = String::from_utf8_lossy(&refused.stderr);
        assert!(
            !refused.status.success()
                && reason.contains("builder")
                && refused.status.code() == Some(1),
            "{reason}"
        );
        // A rejected invocation names its fuller reason (unsupported options,
        // an unapproved workspace or a coordinator profile for another
        // platform). Every reason names the coordinator and says there is no
        // retry, and no reason echoes the private feature list.
        assert!(
            reason.contains("Remote Build refused") && reason.contains("no local retry"),
            "a refusal must say it is final: {reason}"
        );
        assert!(!reason.contains("private"));
    }
    assert_eq!(
        ordinary.stdout,
        output(Command::new(&shim).current_dir(&root).arg("--version")).stdout
    );
    for cwd in [&root, temp.path()] {
        let help = output(
            Command::new(&shim)
                .current_dir(cwd)
                .args(["check", "--help"]),
        );
        assert!(help.status.success());
        assert!(String::from_utf8_lossy(&help.stdout).contains("Usage:"));
    }
    let bypass = output(
        Command::new(&shim)
            .current_dir(&root)
            .env("CRABFARM_ROUTE", "off")
            .args(["test", "--help"]),
    );
    assert!(bypass.status.success());
    assert!(!String::from_utf8_lossy(&bypass.stderr).contains("Remote Build"));
    install(false);
    let stale = crabfarm::route::status(&home, &root);
    assert_eq!(stale.coordinator.as_deref(), Some("builder"));
    assert!(!stale.remote_capable);
    assert!(stale.summary().contains("outdated"));
}
