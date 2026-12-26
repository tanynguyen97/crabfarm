use super::*;

#[cfg(windows)]
#[test]
fn running_legacy_dispatcher_can_be_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let shim = temp.path().join(cargo_name());
    let staged = temp.path().join("staged.tmp");
    let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/PING.EXE");
    std::fs::copy(ping, &shim).unwrap();
    std::fs::write(&staged, b"new").unwrap();
    let mut child = Command::new(&shim)
        .args(["127.0.0.1", "-n", "15"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let modern_result = publish_dispatcher(&staged, &shim, false);
    let modern_shim_preserved = shim.is_file() && staged.is_file();
    let result = publish_dispatcher(&staged, &shim, true);
    let still_running = child.try_wait().is_ok();
    let _ = child.kill();
    child.wait().unwrap();
    assert!(still_running);
    assert!(modern_result.unwrap_err().is::<DispatcherReplaceBlocked>());
    assert!(modern_shim_preserved);
    result.unwrap();
    assert_eq!(std::fs::read(&shim).unwrap(), b"new");
}

#[test]
fn directory_is_not_a_manifest_target() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("nested");
    std::fs::create_dir(&directory).unwrap();
    let args = vec![
        OsString::from("build"),
        OsString::from("--manifest-path"),
        directory.into_os_string(),
    ];
    assert!(target_dir(temp.path(), &args).is_none());
}

#[test]
fn manifest_target_and_ambiguous_directory_are_conservative() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("Cargo.toml"), "[package]").unwrap();
    let args = |s: &[&str]| s.iter().map(OsString::from).collect::<Vec<_>>();
    assert_eq!(
        target_dir(temp.path(), &args(&["test", "--manifest-path=Cargo.toml"])),
        Some(temp.path().canonicalize().unwrap())
    );
    assert!(target_dir(temp.path(), &args(&["-C", "elsewhere", "build"])).is_none());
    assert!(target_dir(temp.path(), &args(&["build", "--manifest-path", "missing"])).is_none());
    assert_eq!(
        target_dir(
            temp.path(),
            &args(&["test", "--", "--manifest-path=missing"])
        ),
        Some(temp.path().to_path_buf())
    );
}

fn git(cwd: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        command.env_remove(name);
    }
    command
        .current_dir(cwd)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    assert_eq!(wait(&mut command).unwrap(), 0);
}

#[test]
fn registration_covers_current_and_future_external_worktrees_not_clones() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("main");
    let home = temp.path().join("home");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init"]);
    git(
        &root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    );
    let existing = temp.path().join("existing");
    git(
        &root,
        &["worktree", "add", "--detach", existing.to_str().unwrap()],
    );
    set_enabled(&home, &existing, true).unwrap();
    assert!(status(&home, &root).registered);
    assert!(status(&home, &existing).registered);
    let worktree = temp.path().join("external");
    git(
        &root,
        &["worktree", "add", "--detach", worktree.to_str().unwrap()],
    );
    assert_eq!(common_dir(&root), common_dir(&worktree));
    assert!(status(&home, &worktree).registered);
    let clone = temp.path().join("clone");
    git(
        temp.path(),
        &["clone", root.to_str().unwrap(), clone.to_str().unwrap()],
    );
    assert!(!status(&home, &clone).registered);
    save_remote(&home, &root, "builder").unwrap();
    assert_eq!(
        status(&home, &existing).coordinator.as_deref(),
        Some("builder")
    );
    let unsupported = [OsString::from("run")];
    assert!(remote::refuse(&home, &worktree, &unsupported).is_err());
    assert!(remote::refuse(&home, &clone, &unsupported).is_ok());
    assert!(set_enabled(&home, &worktree, false).is_err());
    assert!(status(&home, &root).registered);
    assert!(
        !home.join("cargo-route").exists(),
        "registration must not install or change PATH"
    );
}

#[test]
fn ordinary_route_updates_must_not_change_a_legacy_registration() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let home = root.join("home");
    git(root, &["init"]);
    save_remote(&home, root, "builder").unwrap();
    let file = registration(&home, &common_dir(root).unwrap());
    let before = std::fs::read(&file).unwrap();
    for enabled in [true, false] {
        assert!(set_enabled(&home, root, enabled).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }
}

#[test]
fn confirmed_migration_checks_the_preview_and_uses_a_refusal_capable_dispatcher() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let home = temp.path().join("home");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init"]);
    save_remote(&home, &root, "builder").unwrap();

    assert!(migrate_to_wrapper(&home, &preview_migration(&home, &root).unwrap()).is_err());
    let shim_dir = shim_dir(&home);
    std::fs::create_dir_all(&shim_dir).unwrap();
    let shim = shim_dir.join(cargo_name());
    std::fs::write(&shim, b"fixture").unwrap();
    write_setting(
        &shim_dir.join("install.json"),
        &serde_json::to_vec(&Install {
            cargo: PathBuf::from("cargo"),
            crabfarm: PathBuf::from("crabfarm"),
            home: home.clone(),
            remote_build: false,
            blocks_legacy_remote: true,
        })
        .unwrap(),
    )
    .unwrap();

    let preview = preview_migration(&home, &root).unwrap();
    assert_eq!(preview.coordinator(), "builder");
    save_remote(&home, &root, "changed").unwrap();
    assert!(migrate_to_wrapper(&home, &preview).is_err());
    assert_eq!(status(&home, &root).coordinator.as_deref(), Some("changed"));
    let preview = preview_migration(&home, &root).unwrap();
    migrate_to_wrapper(&home, &preview).unwrap();
    assert!(status(&home, &root).registered);
    assert!(status(&home, &root).coordinator.is_none());
}

#[test]
fn uninstall_keeps_the_refusal_layer_for_legacy_records() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let home = temp.path().join("home");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init"]);
    save_remote(&home, &root, "builder").unwrap();
    let dir = shim_dir(&home);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(cargo_name()), b"shim").unwrap();
    write_setting(
        &dir.join("install.json"),
        &serde_json::to_vec(&Install {
            cargo: PathBuf::from("cargo"),
            crabfarm: PathBuf::from("crabfarm"),
            home: home.clone(),
            remote_build: true,
            blocks_legacy_remote: true,
        })
        .unwrap(),
    )
    .unwrap();
    assert!(uninstall(&home).is_err());
    assert!(dir.join(cargo_name()).is_file());
    assert!(dir.join("install.json").is_file());
}

#[test]
fn routes_only_builtin_compile_commands() {
    let args = |s: &[&str]| s.iter().map(OsString::from).collect::<Vec<_>>();
    assert!(supported(&args(&[
        "+nightly",
        "--color",
        "always",
        "test",
        "--",
        "--nocapture"
    ])));
    for command in ["build", "b", "check", "c", "test", "t", "clippy"] {
        assert!(supported(&args(&[command])));
    }
    for command in ["fmt", "metadata", "crabfarm", "my-build", "--version"] {
        assert!(!supported(&args(&[command])));
    }
}

#[test]
fn remote_dispatch_refuses_fmt_aliases_and_allows_builtin_help() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let home = root.join("home");
    git(root, &["init"]);
    save_remote(&home, root, "builder").unwrap();
    let fmt = remote::refuse(&home, root, &["fmt".into()]);
    let help = remote::refuse(&home, root, &["check".into(), "--help".into()]);
    assert_eq!((fmt.is_err(), help.is_ok()), (true, true));
}

#[test]
fn remote_dispatch_ignores_unrelated_broken_git_but_refuses_bad_records() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let broken = temp.path().join("broken");
    let root = temp.path().join("repo");
    std::fs::create_dir(&broken).unwrap();
    std::fs::create_dir(&root).unwrap();
    std::fs::write(broken.join(".git"), "gitdir: nonexistent\n").unwrap();
    git(&root, &["init"]);
    set_enabled(&home, &root, true).unwrap();
    std::fs::write(registration(&home, &common_dir(&root).unwrap()), "bad JSON").unwrap();
    let args = ["check".into()];
    assert!(remote::refuse(&home, &root, &args).is_err());
    assert!(remote::refuse(&home, &broken, &args).is_ok());
}

#[test]
fn remote_dispatch_checks_directory_and_relative_manifest_overrides() {
    let temp = tempfile::tempdir().unwrap();
    let outside = temp.path();
    let root = outside.join("repo");
    let other = outside.join("other");
    let home = outside.join("home");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[workspace]").unwrap();
    git(&root, &["init"]);
    save_remote(&home, &root, "builder").unwrap();
    for args in [
        &["+nightly", "-Z", "unstable-options", "-C", "repo", "check"][..],
        &["-Cother", "check", "--manifest-path=../repo/Cargo.toml"],
        &["-vC", "repo", "check"],
        &["check", "--manifest-path", "repo/Cargo.toml"],
    ] {
        let args = args.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(remote::refuse(&home, outside, &args).is_err(), "{args:?}");
    }
}

#[test]
fn repository_coverage_is_unknown_outside_git_and_enable_rejects_it() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let status = status(&home, temp.path());
    assert!(status.common_dir.is_none());
    assert!(!status.registered);
    assert!(set_enabled(&home, temp.path(), true).is_err());
    assert!(!home.join("cargo-route-repos").exists());
}

#[test]
fn enable_accepts_the_discovered_common_directory_without_project_edits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let home = temp.path().join("home");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init"]);
    let manifest = root.join("Cargo.toml");
    std::fs::write(&manifest, "[workspace]\n").unwrap();
    let before = status(&home, &root);
    assert!(!before.registered);
    let common = before.common_dir.unwrap();
    set_enabled(&home, &common, true).unwrap();
    let after = status(&home, &root);
    assert!(after.registered);
    assert_eq!(after.common_dir, Some(common));
    assert_eq!(std::fs::read_to_string(manifest).unwrap(), "[workspace]\n");
    assert!(!root.join(".cargo").exists());
    assert!(!home.join("cargo-route").exists());
}
