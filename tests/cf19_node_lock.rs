//! CF-19: one node per data directory. The second `crabfarm node` must exit
//! with a clear message and leave everything of the first one alone: its IPC
//! port and token, its job sandboxes (the sweep at start would delete them).

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_crabfarm");

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn crabfarm(home: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env("CRABFARM_HOME", home).env_remove("CRABFARM_LOG");
    c
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    l.local_addr().expect("addr").port()
}

#[test]
fn ipc_discovery_is_not_published_during_toolchain_initialization() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let source = tmp.path().join("rustup_gate.rs");
    std::fs::write(
        &source,
        r#"
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "toolchain") {
        std::fs::write(std::env::var_os("SCAN_STARTED").unwrap(), b"ready").unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !std::path::Path::new(&std::env::var_os("SCAN_RELEASE").unwrap()).exists() {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    let status = std::process::Command::new(std::env::var_os("REAL_RUSTUP").unwrap())
        .args(args).status().unwrap();
    std::process::exit(status.code().unwrap_or(1));
}
"#,
    )
    .unwrap();
    let executable = bin.join(format!("rustup{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&executable)
            .status()
            .unwrap()
            .success()
    );
    let real_rustup = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|p| p.join(format!("rustup{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
        .expect("rustup on PATH");
    std::fs::write(
        home.join("config.toml"),
        "listen = \"127.0.0.1:0\"\nmdns = false\nauto_install = false\n",
    )
    .unwrap();
    assert!(
        crabfarm(&home)
            .args(["farm", "create", "--name", "ready"])
            .stdout(Stdio::null())
            .status()
            .unwrap()
            .success()
    );
    let started = tmp.path().join("scan-started");
    let release = tmp.path().join("scan-release");
    let paths = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let _node = Proc(
        crabfarm(&home)
            .arg("node")
            .env("PATH", paths)
            // macOS discovers rustup under CARGO_HOME before consulting PATH.
            .env("CARGO_HOME", tmp.path())
            .env("REAL_RUSTUP", real_rustup)
            .env("SCAN_STARTED", &started)
            .env("SCAN_RELEASE", &release)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while !started.exists() {
        assert!(Instant::now() < deadline, "toolchain scan never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let published_early = home.join("ipc.port").exists();
    std::fs::write(release, b"continue").unwrap();
    assert!(
        !published_early,
        "IPC discovery published before toolchain initialization completed"
    );
    while !home.join("ipc.port").exists() {
        assert!(Instant::now() < deadline, "ready node never published IPC");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_second_node_on_the_same_directory_exits_and_touches_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "node_name = \"one\"\nlisten = \"127.0.0.1:{}\"\nmdns = false\nslots = 2\nlocal_slots = 1\nauto_install = false\n",
            free_port()
        ),
    )
    .unwrap();
    let status = crabfarm(&home)
        .args(["farm", "create", "--name", "one"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "farm create failed");

    let first = Proc(
        crabfarm(&home)
            .arg("node")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        // Publishing ipc.port precedes completion of node initialization.
        // Wait for an authenticated reply, not just the discovery file.
        if home.join("ipc.port").exists()
            && crabfarm(&home)
                .arg("status")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        {
            break;
        }
        assert!(Instant::now() < deadline, "the first node did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    // A sandbox the start-up sweep of a second node would remove.
    let marker = home.join("jobs").join("running-job");
    std::fs::create_dir_all(&marker).unwrap();
    std::fs::write(marker.join("plain.rs"), b"plaintext source").unwrap();
    let port_before = std::fs::read(home.join("ipc.port")).unwrap();
    let token_before = std::fs::read(home.join("ipc.token")).unwrap();

    let mut second = crabfarm(&home)
        .arg("node")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(s) = second.try_wait().unwrap() {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = second.kill();
            let _ = second.wait();
            panic!("the second node did not exit: it is running next to the first");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = {
        let mut s = String::new();
        if let Some(mut e) = second.stderr.take() {
            std::io::Read::read_to_string(&mut e, &mut s).ok();
        }
        s
    };
    assert!(!status.success(), "the second node must fail");
    assert!(
        out.contains("another crabfarm node is already running"),
        "unclear message: {out}"
    );
    assert!(
        marker.join("plain.rs").exists(),
        "the second node swept the first one's job sandbox"
    );
    assert_eq!(std::fs::read(home.join("ipc.port")).unwrap(), port_before);
    assert_eq!(std::fs::read(home.join("ipc.token")).unwrap(), token_before);
    // The first node still serves.
    let alive = Command::new(BIN)
        .env("CRABFARM_HOME", &home)
        .arg("status")
        .output()
        .unwrap();
    assert!(
        alive.status.success(),
        "the first node stopped answering: {}",
        String::from_utf8_lossy(&alive.stderr)
    );
    drop(first);
}
