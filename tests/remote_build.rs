//! A real CLI and coordinator in separate Windows processes with throwaway farm identities.
#![cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]

use crabfarm::{
    config::{Config, RemoteWorkspace},
    discovery::PeerBook,
    farm,
    proto::*,
    transport,
};
use crabfarm_platform::{capture, proctree};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const CLI: &str = env!("CARGO_BIN_EXE_crabfarm");
const WAIT: Duration = Duration::from_secs(120);

fn remote(home: &Path, member: &Path, args: &[&str]) -> (i32, String) {
    let mut cmd = Command::new(CLI);
    let log = tempfile::tempfile().unwrap();
    cmd.env("CRABFARM_HOME", home)
        .current_dir(member)
        .args(["remote", "--peer", "coordinator"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.try_clone().unwrap());
    // CREATE_NO_WINDOW allocates a hidden console (and a conhost process).
    // This client needs only its redirected streams, so request no console.
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_SUSPENDED, DETACHED_PROCESS};
    cmd.creation_flags(DETACHED_PROCESS | CREATE_SUSPENDED);
    let mut child = cmd.spawn().unwrap();
    let job = proctree::ProcessTree::adopt_std(&child).unwrap();
    let start = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code().unwrap();
        }
        assert!(start.elapsed() < WAIT, "client hung");
        std::thread::sleep(Duration::from_millis(10));
    };
    // Kernel lifetime accounting includes even children that exited between samples.
    assert_eq!(
        job.total_processes().unwrap(),
        1,
        "client spawned a child process"
    );
    use std::io::{Read, Seek};
    let mut log = log;
    log.rewind().unwrap();
    let mut text = String::new();
    log.read_to_string(&mut text).unwrap();
    (code, text)
}

fn save(home: &Path, cfg: &Config) {
    fs::create_dir_all(home).unwrap();
    fs::write(home.join("config.toml"), toml::to_string(cfg).unwrap()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn complete_remote_cargo_session() {
    let tmp = tempfile::tempdir().unwrap();
    let server = tmp.path().join("coordinator");
    let client = tmp.path().join("client");
    let root = tmp.path().join("workspace");
    let member = root.join("app");
    fs::create_dir_all(member.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers=['app']\nresolver='3'\n",
    )
    .unwrap();
    fs::write(
        member.join("Cargo.toml"),
        "[package]\nname='sample'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(member.join("build.rs"),r#"fn main() { println!("cargo:rustc-env=MSG={}",std::fs::read_to_string("message.txt").unwrap()); }"#).unwrap();
    fs::write(
        member.join("src/main.rs"),
        r#"fn main() { println!("{}",env!("MSG")); }"#,
    )
    .unwrap();
    fs::write(member.join("message.txt"), "workspace edit").unwrap();
    let mut cfg = Config {
        remote_workspaces: vec![RemoteWorkspace {
            root: root.clone(),
            environment: None,
            files: [
                "Cargo.toml",
                "app/Cargo.toml",
                "app/build.rs",
                "app/src/main.rs",
                "app/message.txt",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        }],
        ..Config::default()
    };
    save(&client, &cfg);
    save(
        &server,
        &Config {
            listen: "127.0.0.1:0".into(),
            mdns: false,
            auto_install: false,
            remote_build: true,
            ..Config::default()
        },
    );
    let owner = farm::create(&server, "coordinator").unwrap();
    let mut node = Command::new(CLI);
    node.arg("node")
        .env("CRABFARM_HOME", &server)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    proctree::configure(&mut node);
    let mut server_child = node.spawn().unwrap();
    let server_job = proctree::ProcessTree::adopt_std(&server_child).unwrap();
    let start = Instant::now();
    while !server.join("ipc.port").exists() {
        assert!(start.elapsed() < WAIT && server_child.try_wait().unwrap().is_none());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let addr = fs::read_to_string(server.join("listen.addr")).unwrap();
    let invite = crabfarm_management::farm_admin::invite(&server, addr.trim().into()).unwrap();
    crabfarm_management::farm_admin::join(&client, "client", &invite)
        .await
        .unwrap();
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_eq!(code, 0, "{stderr}");
    fs::write(member.join("message.txt"), "second edit").unwrap();
    let (code, stderr) = remote(&client, &member, &["build", "--release", "--bin", "sample"]);
    assert_eq!(code, 0, "{stderr}");
    let returned = capture::run(
        &mut Command::new(root.join("target/release/sample.exe")),
        WAIT,
        4096,
    )
    .unwrap();
    assert!(returned.status.success());
    assert_eq!(
        String::from_utf8_lossy(&returned.stdout).trim(),
        "second edit"
    );
    // Reference build uses the coordinator's direct tools and a distinct target directory.
    let rustc = crabfarm::toolchain::Toolchains::scan(&server, false)
        .unwrap()
        .list()
        .into_iter()
        .find(|i| i.id.release == "1.100.0" && i.id.host == "x86_64-pc-windows-msvc")
        .unwrap()
        .rustc;
    let mut cmd = Command::new(rustc.with_file_name("cargo.exe"));
    cmd.current_dir(&member)
        .args(["build", "--release", "--offline"])
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
        .env("RUSTC", rustc)
        .env("CARGO_TARGET_DIR", tmp.path().join("direct"));
    let reference = capture::run(&mut cmd, WAIT, 1 << 20).unwrap();
    assert!(
        reference.status.success(),
        "{}",
        String::from_utf8_lossy(&reference.stderr)
    );
    let direct = capture::run(
        &mut Command::new(tmp.path().join("direct/release/sample.exe")),
        WAIT,
        4096,
    )
    .unwrap();
    assert_eq!(returned.stdout, direct.stdout);
    assert_eq!(returned.status.code(), direct.status.code());
    fs::write(member.join("src/main.rs"), "fn main() {\n let x = ;\n}\n").unwrap();
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_eq!(code, 101, "{stderr}");
    assert!(
        stderr.replace('/', "\\").contains(&format!(
            "{}:2:",
            member.join("src").join("main.rs").display()
        )),
        "{stderr}"
    );
    cfg.local_only.push(member.to_str().unwrap().into());
    save(&client, &cfg);
    assert!(
        remote(&client, &member, &["check"])
            .1
            .contains("local_only/sensitive")
    );
    cfg.sensitive = std::mem::take(&mut cfg.local_only);
    save(&client, &cfg);
    assert!(
        remote(&client, &member, &["check"])
            .1
            .contains("local_only/sensitive")
    );
    cfg.sensitive.clear();
    save(&client, &cfg);
    server_job.kill();
    server_child.wait().unwrap();
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("unavailable"), "{stderr}");
    // Simulate an older authenticated implementation that closes its dedicated
    // connection on the unknown capability probe. It receives no file frames.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut book = PeerBook::load(&client).unwrap();
    book.peers[0].addrs = vec![listener.local_addr().unwrap().to_string()];
    book.save(&client).unwrap();
    let older = tokio::spawn(async move {
        let mut tls = transport::TlsContext::new(&owner).unwrap();
        tls.host_triple = "x86_64-pc-windows-msvc".into();
        let (tcp, _) = listener.accept().await.unwrap();
        let transport::Accepted::Peer { mut conn, .. } =
            transport::accept(&tls, &owner, tcp).await.unwrap()
        else {
            panic!("not a peer")
        };
        assert!(matches!(
            conn.recv().await.unwrap(),
            Some(Message::RemoteBuildProbe { .. })
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), conn.recv())
                .await
                .is_err()
        );
    });
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("update") || stderr.contains("closed"),
        "{stderr}"
    );
    older.await.unwrap();
}
