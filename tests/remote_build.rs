//! Authenticated legacy Remote Build requests are refused before project payloads.
#![cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]

use crabfarm::{farm, proto::*, transport};
use std::{
    fs,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const CLI: &str = env!("CARGO_BIN_EXE_crabfarm");

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_remote_build_is_refused_before_project_payload() {
    let home = tempfile::tempdir().unwrap();
    let identity = farm::create(home.path(), "legacy-refusal").unwrap();
    let port = free_port();
    fs::write(
        home.path().join("config.toml"),
        format!("node_name = 'legacy-refusal'\nlisten = '127.0.0.1:{port}'\nmdns = false\npeers = []\nslots = 2\nlocal_slots = 2\nauto_install = false\n"),
    )
    .unwrap();
    let mut child = Command::new(CLI)
        .arg("node")
        .env("CRABFARM_HOME", home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !home.path().join("listen.addr").exists() {
        assert!(
            Instant::now() < deadline,
            "node did not publish listen address"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let addr = fs::read_to_string(home.path().join("listen.addr")).unwrap();
    let mut tls = transport::TlsContext::new(&identity).unwrap();
    tls.host_triple = "x86_64-pc-windows-msvc".into();
    let (_, _, mut conn) = transport::connect(&tls, &identity, addr.trim())
        .await
        .unwrap();
    conn.send(&Message::RemoteBuildProbe {
        profile: REMOTE_CARGO,
    })
    .await
    .unwrap();
    let reply = conn.recv().await.unwrap().unwrap();
    assert!(matches!(reply, Message::Error { ref message } if message.contains("retired")));
    conn.send(&Message::RemoteBuildManifest {
        worktree: BlobHash::of(b"must-not-be-read"),
        files: vec![("forbidden.rs".into(), BlobHash::of(b"x"), 1)],
    })
    .await
    .unwrap();
    // On Windows, sending a payload after the server sends a terminal refusal
    // and closes the socket can race with TCP RST (`ConnectionAborted` /
    // `ConnectionReset`) instead of yielding a clean TLS/TCP EOF.
    match conn.recv().await {
        Ok(None) => {}
        Ok(Some(msg)) => panic!("listener accepted project payload after refusal: {msg:?}"),
        Err(err)
            if err.chain().any(|cause| {
                cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
                    matches!(
                        io.kind(),
                        std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset
                    )
                })
            }) => {}
        Err(err) => panic!("unexpected error after refusal: {err:#}"),
    }

    let (_, _, mut query_conn) = transport::connect(&tls, &identity, addr.trim())
        .await
        .unwrap();
    query_conn
        .send(&Message::RemoteQuery {
            id: 1,
            cancel: false,
        })
        .await
        .unwrap();
    let reply = query_conn.recv().await.unwrap().unwrap();
    assert!(matches!(reply, Message::Error { ref message } if message.contains("retired")));
    assert!(
        query_conn.recv().await.unwrap().is_none(),
        "listener kept connection open after refusing RemoteQuery"
    );

    let _ = child.kill();
    let _ = child.wait();
}
