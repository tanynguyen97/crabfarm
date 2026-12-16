use super::*;
use std::sync::Arc;

#[cfg(test)]
async fn coordinator_node(config: &str) -> (tempfile::TempDir, Arc<crate::node::Node>) {
    let dir = tempfile::tempdir().unwrap();
    let id = crate::farm::create(dir.path(), "coordinator").unwrap();
    let node = crate::node::tests::make_test_node(dir.path(), id, 2);
    std::fs::write(dir.path().join("config.toml"), config).unwrap();
    node.reload_settings().unwrap();
    (dir, node)
}

#[tokio::test]
async fn default_node_refuses_before_reserving() {
    let (_dir, node) = coordinator_node("").await;
    let (_tx, mut rx) = mpsc::channel(1);
    let error = reserve(&node, &mut rx).await.unwrap_err();
    let message = error.to_string();
    assert!(message.contains("remote_build = true"), "{message}");
    assert!(!message.contains("restart"), "{message}");
    assert_eq!(node.remote_build_sem.available_permits(), 0);
}

#[tokio::test]
async fn reload_removes_only_obsolete_top_level_hosting_keys() {
    let (dir, node) = coordinator_node("").await;
    let path = dir.path().join("config.toml");
    let kept = "# hosting\nremote_build = false # opt in\n";
    let nested = "[future]\nremote_build_workers = true # unrelated\n";
    std::fs::write(
        &path,
        format!("{kept}remote_build_retain = false\n'remote_build_registry' = false\nremote_build_workers = true\n{nested}"),
    )
    .unwrap();
    node.reload_settings().unwrap();
    assert!(!node.settings().remote_build);
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        format!("{kept}{nested}")
    );
}

#[tokio::test(start_paused = true)]
async fn hosting_flag_alone_enables_both_coordinator_slots() {
    let (_dir, node) = coordinator_node("remote_build = true\n").await;
    assert_eq!(node.remote_build_sem.available_permits(), 2);
}

#[tokio::test(start_paused = true)]
async fn busy_request_waits_until_release_or_coordinator_deadline() {
    let (_dir, node) = coordinator_node("remote_build = true\n").await;
    let _other = node.remote_build_sem.try_acquire().unwrap();
    let held = node.remote_build_sem.try_acquire().unwrap();
    let (_tx, mut rx) = mpsc::channel(1);
    let start = tokio::time::Instant::now();
    let error = reserve(&node, &mut rx).await.unwrap_err();
    assert!(error.to_string().contains("queue deadline"));
    assert_eq!(start.elapsed(), QUEUE_WAIT);

    let request = reserve(&node, &mut rx);
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut request)
            .await
            .is_err()
    );
    drop(held);
    assert!(request.await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn queue_observes_cancel_disconnect_and_shutdown_without_taking_slot() {
    for event in ["cancel", "disconnect", "shutdown"] {
        let (_dir, node) = coordinator_node("remote_build = true\n").await;
        let _other = node.remote_build_sem.try_acquire().unwrap();
        let held = node.remote_build_sem.try_acquire().unwrap();
        let (tx, mut rx) = mpsc::channel(1);
        let request = reserve(&node, &mut rx);
        tokio::pin!(request);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), &mut request)
                .await
                .is_err()
        );
        match event {
            "cancel" => tx.send(Message::Cancel).await.unwrap(),
            "disconnect" => drop(tx),
            _ => node.shutdown.cancel(),
        }
        drop(held); // Cancellation wins even when both branches are ready.
        assert!(request.await.unwrap_err().to_string().contains(event));
        assert_eq!(node.remote_build_sem.available_permits(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn live_reload_disables_waiting_admission_and_preserves_held_slots() {
    let (dir, node) = coordinator_node("").await;
    assert_eq!(node.remote_build_sem.available_permits(), 0);
    std::fs::write(dir.path().join("config.toml"), "remote_build = true\n").unwrap();
    node.reload_settings().unwrap();
    assert_eq!(node.remote_build_sem.available_permits(), 2);
    let first = node.remote_build_sem.try_acquire().unwrap();
    let (_tx, mut rx) = mpsc::channel(1);
    let second = reserve(&node, &mut rx).await.unwrap();
    assert_eq!(node.remote_build_sem.available_permits(), 0);

    // Disabling hosting wakes a queued request and refuses it without
    // disturbing the builds already admitted.
    let (_third_tx, mut third_rx) = mpsc::channel(1);
    let third = reserve(&node, &mut third_rx);
    tokio::pin!(third);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut third)
            .await
            .is_err()
    );
    std::fs::write(dir.path().join("config.toml"), "remote_build = false\n").unwrap();
    node.reload_settings().unwrap();
    let error = tokio::time::timeout(Duration::from_secs(1), third)
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.to_string().contains("remote_build = true"));
    assert_eq!(node.remote_build_sem.available_permits(), 0);

    // Re-enabling does not forget the holders from before the reload.
    std::fs::write(dir.path().join("config.toml"), "remote_build = true\n").unwrap();
    node.reload_settings().unwrap();
    assert_eq!(node.remote_build_sem.available_permits(), 0);
    drop(second);
    assert_eq!(node.remote_build_sem.available_permits(), 1);
    drop(first);
    assert_eq!(node.remote_build_sem.available_permits(), 2);
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[tokio::test]
async fn reports_exit_code_and_both_pipes() {
    let (tx, mut rx) = mpsc::channel(2);
    let mut cmd = Command::new("cmd.exe");
    use std::os::windows::process::CommandExt;
    cmd.args(["/D", "/C"])
        .raw_arg("(echo out)&(1>&2 echo err)&exit /B 17");
    let code = run_cargo(cmd, &CancellationToken::new(), Duration::from_secs(10), tx)
        .await
        .unwrap();
    assert_eq!(code, 17);
    let mut lines = Vec::new();
    while let Some(line) = rx.recv().await {
        lines.push(line);
    }
    lines.sort();
    assert_eq!(lines, [(false, "out".into()), (true, "err".into())]);
}

// Run this same harness as a tiny, bounded process-tree fixture. The root and
// descendant hold stdout open as a real build script and its helper might.
#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
const FIXTURE: &str = "remote_coordinator::tests::build_process_fixture";

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn fixture_command(dir: &std::path::Path, role: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", FIXTURE, "--nocapture"])
        .env("CRABFARM_TEST_TREE_ROLE", role)
        .current_dir(dir);
    cmd
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn build_process_fixture() {
    let Ok(role) = std::env::var("CRABFARM_TEST_TREE_ROLE") else {
        return;
    };
    if role == "root" {
        let child = fixture_command(std::path::Path::new("."), "leaf")
            .spawn()
            .unwrap();
        std::fs::write("root", std::process::id().to_string()).unwrap();
        // The tests own the process tree, including the leaf after root exits.
        drop(child);
    } else if role == "giant-line" {
        use std::io::Write;
        let _ = std::io::stdout().write_all(&vec![
            b'x';
            crabfarm_compiler::artifacts::MAX_DIAGNOSTIC_LINE
                + 1
        ]);
        return;
    } else {
        std::fs::write(&role, std::process::id().to_string()).unwrap();
    }
    let end = std::time::Instant::now() + Duration::from_secs(40);
    while std::time::Instant::now() < end {
        if role == "root" && std::path::Path::new("finish-root").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
async fn process_handle(dir: &std::path::Path, role: &str) -> std::os::windows::io::OwnedHandle {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
    let pid = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(pid) = std::fs::read_to_string(dir.join(role))
                .ok()
                .and_then(|s| s.parse().ok())
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fixture did not report readiness");
    // SAFETY: open a wait-only handle to the actual fixture; retain its identity
    // rather than looking up a potentially recycled PID after cleanup.
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        assert!(!h.is_null());
        OwnedHandle::from_raw_handle(h)
    }
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[tokio::test]
async fn timeout_cancel_and_normal_exit_clean_only_the_owned_tree() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let dir = tempfile::tempdir().unwrap();
    let mut unrelated = tokio::process::Command::from(fixture_command(dir.path(), "other"))
        .kill_on_drop(true)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    for event in ["cancel", "deadline", "finish-root", "abort-task"] {
        let dir = tempfile::tempdir().unwrap();
        let cmd = fixture_command(dir.path(), "root");
        let token = CancellationToken::new();
        let cancel = token.clone();
        let (tx, _rx) = mpsc::channel(32);
        let work =
            tokio::spawn(async move { run_cargo(cmd, &cancel, Duration::from_secs(20), tx).await });
        let root = process_handle(dir.path(), "root").await;
        let leaf = process_handle(dir.path(), "leaf").await;
        match event {
            "cancel" => token.cancel(),
            "deadline" => {
                tokio::time::pause();
                tokio::time::advance(Duration::from_secs(20)).await;
                tokio::time::resume();
            }
            "finish-root" => std::fs::write(dir.path().join(event), "").unwrap(),
            _ => work.abort(),
        }
        let result = tokio::time::timeout(Duration::from_secs(4), work)
            .await
            .unwrap();
        match event {
            "finish-root" => assert_eq!(result.unwrap().unwrap(), 0),
            "abort-task" => assert!(result.unwrap_err().is_cancelled()),
            _ => assert!(result.unwrap().unwrap_err().to_string().contains(event)),
        }
        for handle in [root, leaf] {
            // SAFETY: owned handles remain valid for the wait.
            assert_eq!(
                unsafe { WaitForSingleObject(handle.as_raw_handle(), 2000) },
                WAIT_OBJECT_0,
                "surviving owned process on {event}"
            );
        }
        assert!(
            unrelated.try_wait().unwrap().is_none(),
            "unrelated process killed on {event}"
        );
    }
    unrelated.kill().await.unwrap();
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[tokio::test]
async fn rejects_unterminated_oversized_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _rx) = mpsc::channel(8);
    let result = run_cargo(
        fixture_command(dir.path(), "giant-line"),
        &CancellationToken::new(),
        Duration::from_secs(10),
        tx,
    )
    .await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("line exceeds budget")
    );
}
