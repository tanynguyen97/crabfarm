use super::*;

#[test]
fn missing_companion_gives_an_actionable_error() {
    let directory = tempfile::tempdir().unwrap();
    let cli = directory.path().join("crabfarm");
    let error = launch(&cli).unwrap_err().to_string();
    assert!(error.contains("crabfarm-ui"), "{error}");
    assert!(error.contains("install the desktop companion"), "{error}");
}

#[test]
fn repeated_launches_notify_the_owner_and_release_allows_reopening() {
    let home = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    let owner = Instance::acquire_or_notify(home.path(), &exe)
        .unwrap()
        .unwrap();
    assert!(!owner.take_open_request());
    for _ in 0..3 {
        assert!(
            Instance::acquire_or_notify(home.path(), &exe)
                .unwrap()
                .is_none()
        );
    }
    assert!(owner.open_requested());
    assert!(owner.take_open_request());
    assert!(!owner.take_open_request());
    drop(owner);
    assert!(
        Instance::acquire_or_notify(home.path(), &exe)
            .unwrap()
            .is_some()
    );
}

#[test]
fn simultaneous_launches_have_exactly_one_owner() {
    let home = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    let start = std::sync::Barrier::new(8);
    let acquired = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let threads = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    let instance = Instance::acquire_or_notify(home.path(), &exe).unwrap();
                    acquired.wait(); // Keep the winning lock alive until all have tried.
                    instance
                })
            })
            .collect::<Vec<_>>();
        let instances = threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(instances.iter().filter(|i| i.is_some()).count(), 1);
        assert!(
            instances
                .iter()
                .flatten()
                .next()
                .unwrap()
                .take_open_request()
        );
    });
}

#[test]
fn different_worktree_executables_and_homes_remain_independent() {
    let home = tempfile::tempdir().unwrap();
    let other_home = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    let other_exe = home.path().join("other-ui");
    std::fs::write(&other_exe, b"fixture").unwrap();
    let _first = Instance::acquire_or_notify(home.path(), &exe)
        .unwrap()
        .unwrap();
    let _other_build = Instance::acquire_or_notify(home.path(), &other_exe)
        .unwrap()
        .unwrap();
    let _other_home = Instance::acquire_or_notify(other_home.path(), &exe)
        .unwrap()
        .unwrap();
}

#[test]
fn instance_owner_child() {
    let Some(home) = std::env::var_os("CRABFARM_TEST_UI_OWNER_HOME") else {
        return;
    };
    let home = PathBuf::from(home);
    let _owner = Instance::acquire_or_notify(&home, &std::env::current_exe().unwrap())
        .unwrap()
        .unwrap();
    std::fs::write(home.join("ready"), b"").unwrap();
    // Bound the fixture lifetime even if its supervising test unexpectedly exits.
    std::thread::sleep(std::time::Duration::from_secs(10));
}

#[test]
fn process_ownership_survives_duplicates_and_recovers_after_a_crash() {
    let home = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(&exe)
        .args(["--exact", "ui::tests::instance_owner_child"])
        .env("CRABFARM_TEST_UI_OWNER_HOME", home.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !home.path().join("ready").is_file() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let ready = home.path().join("ready").is_file();
    let duplicate = Instance::acquire_or_notify(home.path(), &exe);
    // Kill only this recorded fixture child, simulating abnormal termination.
    let _ = child.kill();
    child.wait().unwrap();
    assert!(ready, "owner child must start within five seconds");
    assert!(
        duplicate.unwrap().is_none(),
        "a separate process must own the lock"
    );
    let reopened = Instance::acquire_or_notify(home.path(), &exe)
        .unwrap()
        .unwrap();
    assert!(
        reopened.take_open_request(),
        "the duplicate left an open request"
    );
}
