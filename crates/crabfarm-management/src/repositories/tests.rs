use super::*;

fn git(path: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    isolate_git(&mut command);
    let output = command.current_dir(path).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn checked_repositories_survive_restart_and_disabled_entries_are_retained() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let home = temp.path().join("home");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init"]);
    remember(&home, &repo).unwrap();
    let entries = list(&home).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].enabled);
    assert!(entries[0].coordinator.is_none());
    crate::route::set_enabled(&home, &repo, true).unwrap();
    remember(&home, &repo).unwrap();
    assert_eq!(list(&home).unwrap().len(), 1);
    assert!(list(&home).unwrap()[0].enabled);
    assert!(list(&home).unwrap()[0].coordinator.is_none());
    crate::route::set_enabled(&home, &repo, false).unwrap();
    assert!(!list(&home).unwrap()[0].enabled);
}

#[test]
fn invalid_paths_are_not_remembered() {
    let temp = tempfile::tempdir().unwrap();
    assert!(remember(temp.path(), Path::new("relative")).is_err());
    assert!(remember(temp.path(), temp.path()).is_err());
    assert!(list(temp.path()).unwrap().is_empty());
}

#[test]
fn demo_is_small_isolated_and_cleaned_after_success_or_failure() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let home = temp.path().join("home");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init"]);
    std::fs::write(repo.join("keep.txt"), "user content").unwrap();
    git(&repo, &["add", "."]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "fixture",
        ],
    );
    let other = temp.path().join("other-worktree");
    git(
        &repo,
        &["worktree", "add", "--detach", other.to_str().unwrap()],
    );
    remember(&home, &repo).unwrap();
    remember(&home, &other).unwrap();
    assert_eq!(list(&home).unwrap().len(), 1);
    git(&repo, &["worktree", "remove", other.to_str().unwrap()]);
    assert!(!list(&home).unwrap()[0].available);
    for success in [false, true] {
        let result = probe(&home, &repo, true, |cwd, target| {
            assert_ne!(cwd, repo);
            assert!(crate::route::common_dir(cwd) == crate::route::common_dir(&repo));
            assert!(cwd.join("src/lib.rs").is_file());
            assert!(!cwd.join("keep.txt").exists());
            std::fs::create_dir_all(target)?;
            std::fs::write(target.join("generated"), "temporary")?;
            anyhow::ensure!(success, "simulated compile failure");
            Ok(())
        });
        assert_eq!(result.is_ok(), success);
        assert_eq!(
            std::fs::read_dir(home.join("repository-tests"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("keep.txt")).unwrap(),
            "user content"
        );
        let mut command = Command::new("git");
        isolate_git(&mut command);
        let worktrees = command
            .current_dir(&repo)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(worktrees.stdout)
                .unwrap()
                .matches("worktree ")
                .count(),
            1
        );
    }
}

#[test]
fn cli_opt_ins_are_imported_without_ui_history() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let home = temp.path().join("home");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init"]);
    crate::route::set_enabled(&home, &repo, true).unwrap();
    let entries = list(&home).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].enabled && entries[0].available);
    crate::route::set_enabled(&home, &repo, false).unwrap();
    let entries = list(&home).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].enabled);
}

#[test]
fn retired_registration_loads_inventory_and_refuses_wrapper_probes() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let home = temp.path().join("home");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init"]);
    crate::route::save_remote(&home, &repo, "builder").unwrap();
    let inventory = list(&home).unwrap();
    assert_eq!(inventory.len(), 1);
    assert!(inventory[0].enabled && inventory[0].available);
    assert_eq!(inventory[0].coordinator.as_deref(), Some("builder"));
    let refusals = [false, true].map(|demo| {
        let error = test(&home, &repo, Path::new("missing-cli"), demo)
            .unwrap_err()
            .to_string();
        error.contains("wrapper-only") && error.contains("route test")
    });
    assert_eq!(refusals, [true, true]);
    let repository = temp.path().join("missing");
    std::fs::rename(&repo, &repository).unwrap();
    let inventory = list(&home).unwrap();
    assert_eq!(inventory.len(), 1);
    assert!(!inventory[0].available);
    assert_eq!(inventory[0].coordinator.as_deref(), Some("builder"));
}

#[test]
fn npm_root_checks_for_a_script_before_cargo_toolchain_lookup() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let home = temp.path().join("home");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init"]);
    crate::route::set_enabled(&home, &repo, true).unwrap();
    std::fs::write(repo.join("package.json"), "{}").unwrap();
    let error = test(&home, &repo, Path::new("missing-cli"), false).unwrap_err();
    assert!(error.to_string().contains("scripts.check"), "{error}");
    assert!(!home.join("repository-tests").exists());
}

#[test]
#[ignore = "requires installed Node.js and npm"]
fn npm_repository_runs_selected_script_and_cleans_up_after_success_and_failure() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo with spaces");
    let home = temp.path().join("home");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init"]);
    crate::route::set_enabled(&home, &repo, true).unwrap();
    std::fs::write(repo.join("package.json"), r#"{"scripts":{"precheck":"node -e \"process.exit(1)\"","check":"node check.cjs","test":"node -e \"process.exit(1)\""}}"#).unwrap();
    for status in [0, 1] {
        std::fs::write(repo.join("check.cjs"), format!("process.exit({status});")).unwrap();
        let result = test(&home, &repo, Path::new("missing-cli"), false);
        if status == 0 {
            assert_eq!(
                result.unwrap(),
                "npm run check passed locally. No remote test ran."
            );
        } else {
            let error = result.unwrap_err();
            assert!(
                matches!(error.downcast_ref(), Some(ProbeIssue::NpmCheckFailed)),
                "{error}"
            );
            assert!(error.to_string().contains("npm run check"), "{error}");
        }
        assert_eq!(
            std::fs::read_dir(home.join("repository-tests"))
                .unwrap()
                .count(),
            0
        );
    }
}
