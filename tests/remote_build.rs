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
    cmd.args(["remote", "--peer", "coordinator"]);
    client_command(cmd, home, member, args)
}

fn client_command(mut cmd: Command, home: &Path, member: &Path, args: &[&str]) -> (i32, String) {
    let log = tempfile::tempfile().unwrap();
    cmd.env("CRABFARM_HOME", home)
        .current_dir(member)
        .env_remove("CRABFARM_ROUTE")
        .args(args)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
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

fn workflows(client: &Path, root: &Path, rustc: &Path, cfg: &mut Config) {
    let member = root.join("app");
    let sibling = root.with_file_name("derive_answer");
    fs::create_dir_all(sibling.join("src")).unwrap();
    fs::write(
        sibling.join("Cargo.toml"),
        "[package]\nname='derive_answer'\nversion='0.1.0'\nedition='2024'\n[lib]\nproc-macro=true",
    )
    .unwrap();
    fs::write(sibling.join("src/lib.rs"),r#"extern crate proc_macro;
        #[proc_macro] pub fn answer(_:proc_macro::TokenStream)->proc_macro::TokenStream { "42".parse().unwrap() }"#).unwrap();
    fs::write(member.join("Cargo.toml"),"[package]\nname='sample'\nversion='0.1.0'\nedition='2024'\n[dependencies]\nderive_answer={path='../../derive_answer'}").unwrap();
    fs::write(
        member.join("native.cpp"),
        r#"#include <stdint.h>
        #include <answer.h>
        extern "C" __declspec(dllexport) int32_t native_answer() {return ANSWER;}"#,
    )
    .unwrap();
    fs::create_dir(member.join("headers")).unwrap();
    fs::write(member.join("headers/answer.h"), "#define ANSWER 42\n").unwrap();
    fs::write(member.join("build.rs"),r#"fn main(){
        for key in ["CARGO_HOME", "CARGO_TARGET_DIR", "TEMP", "TMP", "CARGO_MANIFEST_DIR", "OUT_DIR"] {
            let path = std::env::var(key).unwrap();
            assert!(!path.starts_with(r"\\?\"), "{key} uses a verbatim path");
        }
        let out=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let profile=out.ancestors().find(|p|p.ends_with("debug")).unwrap();
        let manifest=std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
        assert!(std::process::Command::new("cl.exe").current_dir(&out)
            .args(["/nologo","/LD","/I"]).arg(manifest.join("headers"))
            .arg(manifest.join("native.cpp")).status().unwrap().success());
        let dll = profile.join("native.dll");
        std::fs::copy(out.join("native.dll"), &dll).unwrap();
        // A PE overlay leaves the DLL loadable and exercises the raised frame cap.
        std::fs::OpenOptions::new().write(true).open(dll).unwrap().set_len(32 << 20).unwrap();
        println!("cargo:rustc-link-search=native={}",out.display());
        println!("cargo:rustc-link-lib=dylib=native");
    }"#).unwrap();
    let main = member.join("src/main.rs");
    fs::write(&main,r#"unsafe extern "C" {fn native_answer()->i32;}
        fn main(){let value=unsafe{native_answer()};assert_eq!(value,derive_answer::answer!());println!("{value}");}
        #[test] fn broken(){panic!("intentional failure");}"#).unwrap();
    cfg.remote_workspaces[0]
        .files
        .extend(["app/native.cpp".into(), "app/headers/answer.h".into()]);
    save(client, cfg);
    assert!(
        remote(client, &member, &["build"])
            .1
            .contains("outside workspace")
    );
    cfg.remote_workspaces[0].external_files = vec![
        "derive_answer/Cargo.toml".into(),
        "derive_answer/src/lib.rs".into(),
    ];
    save(client, cfg);
    let direct = root.with_file_name("reference");
    let reference = |args: &[&str]| {
        let mut cmd = Command::new(rustc.with_file_name("cargo.exe"));
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        cmd.env_clear()
            .env("SystemRoot", &system)
            .env("TMP", root)
            .env("TEMP", root)
            .current_dir(&member)
            .args(args)
            .args(["--offline", "-j2", "--color=never"])
            .env("RUSTC", rustc)
            .env("CARGO_HOME", direct.join("home"))
            .env("CARGO_TARGET_DIR", &direct);
        let profile = crabfarm_compiler::msvc_linking::discover(rustc).unwrap();
        profile.configure(&mut cmd).unwrap();
        cmd.env("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER", profile.linker);
        crabfarm_compiler::remote_workspace::configure_native(&mut cmd, rustc, &system).unwrap();
        capture::run(&mut cmd, WAIT, 1 << 20).unwrap()
    };
    let (code, log) = remote(
        client,
        &member,
        &["build", "--symbols", "--runtime", "native.dll"],
    );
    assert_eq!(code, 0, "{log}");
    assert_eq!(
        fs::metadata(root.join("target/debug/native.dll"))
            .unwrap()
            .len(),
        REMOTE_BUILD_MAX_BINARY as u64,
    );
    let built = reference(&["build"]);
    assert_eq!(
        built.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let run = |dir: &Path| {
        capture::run(
            Command::new(dir.join("debug/sample.exe")).current_dir(dir),
            WAIT,
            4096,
        )
        .unwrap()
    };
    let actual = run(&root.join("target"));
    assert!(actual.status.success());
    assert_eq!(actual.stdout, run(&direct).stdout);
    let pdb = fs::read(root.join("target/debug/sample.pdb")).unwrap();
    let source = fs::canonicalize(&main).unwrap();
    let source = source.to_string_lossy().replace('/', "\\");
    let source = source.strip_prefix(r"\\?\").unwrap_or(&source).to_owned();
    assert!(
        pdb.windows(source.len())
            .any(|s| s.eq_ignore_ascii_case(source.as_bytes())),
        "missing client path in PDB"
    );
    let id = log
        .lines()
        .find_map(|l| l.strip_prefix("Remote Build ID: "))
        .unwrap();
    assert!(
        remote(client, &member, &["status", id])
            .1
            .contains("Finished(0)")
    );
    let failed = reference(&["test"]);
    let (code, log) = remote(client, &member, &["test"]);
    assert_eq!(failed.status.code(), Some(101));
    assert_eq!(code, 101, "{log}");
    assert!(
        log.contains("intentional failure")
            && String::from_utf8_lossy(&failed.stdout).contains("intentional failure"),
        "{log}"
    );
    fs::write(main, "#![deny(clippy::eq_op)]\nfn main(){assert!(1==1);}").unwrap();
    let lint = reference(&["clippy", "--message-format=json"]);
    let (code, log) = remote(client, &member, &["clippy", "--json"]);
    assert_eq!(code, 101, "{log}");
    assert_eq!(lint.status.code(), Some(code));
    let diagnostic = |text: &str| {
        text.lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|v| v["message"]["code"]["code"] == "clippy::eq_op")
            .map(|v| v["message"]["message"].clone())
    };
    assert!(diagnostic(&log).is_some(), "{log}");
    assert_eq!(
        diagnostic(&log),
        diagnostic(&String::from_utf8_lossy(&lint.stdout))
    );
}

fn registry(client: &Path, root: &Path, cfg: &mut Config, server_tree: &Path) {
    let member = root.join("app");
    fs::write(
        member.join("Cargo.toml"),
        "[package]\nname='sample'\nversion='0.1.0'\nedition='2024'\n[dependencies]\nitoa='=1.0.19'",
    )
    .unwrap();
    fs::write(
        member.join("src/main.rs"),
        r#"fn main(){println!("{}",itoa::Buffer::new().format(42));}"#,
    )
    .unwrap();
    let policy = &mut cfg.remote_workspaces[0];
    policy.external_files.clear();
    policy.files.retain(|p| !p.ends_with("build.rs"));
    save(client, cfg);
    assert_ne!(remote(client, &member, &["check"]).0, 0);
    cfg.remote_workspaces[0].registry = true;
    save(client, cfg);
    assert!(
        remote(client, &member, &["check"])
            .1
            .contains("approved Cargo.lock")
    );
    fs::write(
        root.join("Cargo.lock"),
        r#"version = 4
[[package]]
name = "sample"
version = "0.1.0"
dependencies = ["itoa"]
[[package]]
name = "itoa"
version = "1.0.19"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "3bd1574e617a9a6c1f8f8181bd7e841e1f20e4277607ef28945765188d6284d4"
"#,
    )
    .unwrap();
    cfg.remote_workspaces[0].files.push("Cargo.lock".into());
    save(client, cfg);
    if std::env::var_os("CRABFARM_TEST_REGISTRY").is_some() {
        let (code, log) = remote(client, &member, &["check"]);
        assert_eq!(code, 0, "{log}");
        assert!(server_tree.join("cargo-home/registry/cache").is_dir());
        let (code, log) = remote(client, &member, &["check"]);
        assert_eq!(code, 0, "{log}");
        assert!(log.contains("Fresh itoa"), "{log}");
    }
}

async fn cancel_running(client: &Path, member: &Path, addr: &str) {
    let id = farm::load(client).unwrap().unwrap();
    let mut tls = transport::TlsContext::new(&id).unwrap();
    tls.host_triple = "x86_64-pc-windows-msvc".into();
    let (_, _, mut conn) = transport::connect(&tls, &id, addr).await.unwrap();
    conn.send(&Message::RemoteBuildProbe {
        profile: REMOTE_CARGO,
    })
    .await
    .unwrap();
    assert!(matches!(
        conn.recv().await.unwrap(),
        Some(Message::RemoteBuildReady { .. })
    ));
    for (relative, bytes) in [
        (
            "Cargo.toml",
            "[package]\nname='waiter'\nversion='0.1.0'\nedition='2024'",
        ),
        (
            "src/main.rs",
            r#"fn main(){} #[test] fn slow(){std::thread::sleep(std::time::Duration::from_secs(45));}"#,
        ),
    ] {
        conn.send(&Message::RemoteBuildFile {
            relative: relative.into(),
            contents: bytes.as_bytes().to_vec(),
        })
        .await
        .unwrap();
    }
    conn.send(&Message::RemoteCargo(CargoRequest {
        dir: String::new(),
        project: String::new(),
        action: CargoAction::Test,
        release: false,
        bin: None,
        json: false,
        registry: false,
        symbol_root: None,
        runtime: vec![],
        args: vec![],
    }))
    .await
    .unwrap();
    let Some(Message::RemoteStarted { id }) = conn.recv().await.unwrap() else {
        panic!("missing ID")
    };
    let id = format!("{id:032x}");
    loop {
        match conn.recv().await.unwrap().unwrap() {
            Message::Stdout { line } if line.contains("running 1 test") => break,
            Message::Stdout { .. } | Message::Stderr { .. } => (),
            _ => panic!("test failed to start"),
        }
    }
    assert!(
        remote(client, member, &["status", &id])
            .1
            .contains("Running")
    );
    assert_eq!(remote(client, member, &["cancel", &id]).0, 0);
    assert!(matches!(
        conn.recv().await.unwrap(),
        Some(Message::Error { .. })
    ));
    assert!(
        remote(client, member, &["status", &id])
            .1
            .contains("Cancelled")
    );
}

async fn retained_connection(
    home: &Path,
    addr: &str,
) -> transport::FramedConn<transport::ClientStream> {
    let id = farm::load(home).unwrap().unwrap();
    let mut tls = transport::TlsContext::new(&id).unwrap();
    tls.host_triple = "x86_64-pc-windows-msvc".into();
    let (_, _, mut conn) = transport::connect(&tls, &id, addr).await.unwrap();
    conn.send(&Message::RemoteBuildProbe {
        profile: REMOTE_BUILD_RETAINED,
    })
    .await
    .unwrap();
    assert!(matches!(
        conn.recv().await.unwrap(),
        Some(Message::RemoteBuildReady {
            profile: REMOTE_BUILD_RETAINED,
            ..
        })
    ));
    conn
}

async fn interrupted_sync(client: &Path, root: &Path, addr: &str, server_tree: &Path) {
    let worktree = BlobHash::of(root.canonicalize().unwrap().as_os_str().as_encoded_bytes());
    let bytes = b"interrupted edit";
    let hash = BlobHash::of(bytes);
    let manifest = Message::RemoteBuildManifest {
        worktree,
        files: vec![("app/message.txt".into(), hash, bytes.len() as u32)],
    };
    let mut first = retained_connection(client, addr).await;
    first.send(&manifest).await.unwrap();
    assert_eq!(
        first.recv().await.unwrap(),
        Some(Message::RemoteBuildMissing { hashes: vec![hash] })
    );
    first
        .send(&Message::RemoteBuildBlob {
            hash,
            contents: bytes.to_vec(),
        })
        .await
        .unwrap();
    // Hold a second authenticated transfer for the same identity/root behind the first.
    let mut second = retained_connection(client, addr).await;
    second.send(&manifest).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(250), second.recv())
            .await
            .is_err()
    );
    drop(first); // all content sent, but no Run/commit
    assert_eq!(
        tokio::time::timeout(WAIT, second.recv())
            .await
            .unwrap()
            .unwrap(),
        Some(Message::RemoteBuildMissing { hashes: vec![hash] })
    );
    drop(second);
    assert_eq!(
        fs::read(server_tree.join("workspace/app/message.txt")).unwrap(),
        b"workspace edit"
    );
    assert!(server_tree.join("workspace/app/src/main.rs").is_file());
}

fn concurrent_worktrees(client: &Path, root: &Path, server: &Path, cfg: &mut Config) {
    let other = root.with_file_name("second-worktree");
    let script = r#"fn main() {
        let temp = std::path::PathBuf::from(std::env::var_os("TMP").unwrap());
        std::fs::write(temp.join("started"), []).unwrap();
        let start = std::time::Instant::now();
        while !temp.join("continue").exists() {
            assert!(start.elapsed().as_secs() < 45);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        println!("cargo:rustc-env=MSG={}",std::fs::read_to_string("message.txt").unwrap());
    }"#;
    fs::write(root.join("app/build.rs"), script).unwrap();
    let mut policy = cfg.remote_workspaces[0].clone();
    policy.root = other.clone();
    for path in &policy.files {
        let dest = other.join(path);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(root.join(path), dest).unwrap();
    }
    fs::write(other.join("app/message.txt"), "independent").unwrap();
    cfg.remote_workspaces.push(policy);
    save(client, cfg);
    std::thread::scope(|s| {
        let handles = [root, &other]
            .map(|tree| s.spawn(move || remote(client, &tree.join("app"), &["build"])));
        let start = Instant::now();
        loop {
            let active: Vec<_> = fs::read_dir(server.join("remote-workspaces"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.join("tmp/started").exists())
                .collect();
            if active.len() == 2 {
                for p in active {
                    assert!(p.join("output/debug/build").is_dir());
                    fs::write(p.join("tmp/continue"), []).unwrap();
                }
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(45),
                "independent build scripts did not overlap"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        for h in handles {
            let (code, stderr) = h.join().unwrap();
            assert_eq!(code, 0, "{stderr}");
        }
    });
    for (tree, expected) in [(root, "second edit"), (&other, "independent")] {
        let out = capture::run(
            &mut Command::new(tree.join("target/debug/sample.exe")),
            WAIT,
            4096,
        )
        .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
    }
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
    fs::write(member.join("obsolete.txt"), "first snapshot only").unwrap();
    let mut cfg = Config {
        remote_workspaces: vec![RemoteWorkspace {
            coordinators: vec!["missing".into(), "coordinator".into()],
            workers: false,
            external_files: vec![],
            registry: false,
            root: root.clone(),
            retain: true,
            environment: None,
            files: [
                "Cargo.toml",
                "app/Cargo.toml",
                "app/build.rs",
                "app/src/main.rs",
                "app/message.txt",
                "app/obsolete.txt",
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
            prefer_remote: true,
            ..Config::default()
        },
    );
    let config_path = server.join("config.toml");
    let server_config = fs::read_to_string(&config_path).unwrap();
    fs::write(
        &config_path,
        format!(
            "remote_build_retain = false\nremote_build_registry = false\nremote_build_workers = false\n{server_config}"
        ),
    )
    .unwrap();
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
    assert_eq!(fs::read_to_string(config_path).unwrap(), server_config);
    let addr = fs::read_to_string(server.join("listen.addr")).unwrap();
    let invite = crabfarm_management::farm_admin::invite(&server, addr.trim().into()).unwrap();
    crabfarm_management::farm_admin::join(&client, "client", &invite)
        .await
        .unwrap();
    // An old file-list approval still selects the disposable profile, even on
    // a host capable of retention. Turning off retention must refuse rather
    // than silently uploading the file list under a different policy.
    cfg.remote_workspaces[0].retain = false;
    save(&client, &cfg);
    let check = |client: &Path| {
        use crabfarm_management::remote_build::check_coordinator;
        let path = member.clone();
        let home = client.to_owned();
        let peer = owner.node_id;
        tokio::task::spawn_blocking(move || check_coordinator(&home, &path, peer))
    };
    use crabfarm_management::remote_build::{CargoProfile, CoordinatorCheck};
    assert_eq!(
        check(&client).await.unwrap(),
        CoordinatorCheck::Ready(CargoProfile::Ephemeral)
    );
    assert!(!root.join("target").exists());
    assert!(!server.join("remote-workspaces").exists());
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!server.join("remote-workspaces").exists());
    cfg.remote_workspaces[0].retain = true;
    cfg.retain_blobs = false;
    save(&client, &cfg);
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("requires retain_blobs"), "{stderr}");
    assert!(!server.join("remote-workspaces").exists());
    cfg.retain_blobs = true;
    save(&client, &cfg);
    assert_eq!(
        check(&client).await.unwrap(),
        CoordinatorCheck::Ready(CargoProfile::Retained)
    );
    assert!(!server.join("remote-workspaces").exists());
    let args = ["build", "--release", "--bin", "sample"];
    let mut auto = Command::new(CLI);
    auto.args(["remote", "--peer", "auto"]);
    let (code, stderr) = client_command(auto, &client, &member, &["check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("warm=false"), "{stderr}");
    let worker = tmp.path().join("worker");
    save(
        &worker,
        &Config {
            listen: "127.0.0.1:0".into(),
            peers: vec![addr.trim().into()],
            mdns: false,
            auto_install: false,
            ..Config::default()
        },
    );
    let invite = crabfarm_management::farm_admin::invite(&server, addr.trim().into()).unwrap();
    crabfarm_management::farm_admin::join(&worker, "worker", &invite)
        .await
        .unwrap();
    let mut worker_cmd = Command::new(CLI);
    worker_cmd.arg("node").env("CRABFARM_HOME", &worker);
    proctree::configure(&mut worker_cmd);
    let mut worker_child = worker_cmd.spawn().unwrap();
    let worker_job = proctree::ProcessTree::adopt_std(&worker_child).unwrap();
    let status = || {
        let server = server.clone();
        tokio::task::spawn_blocking(move || crabfarm::cargo_cmd::query_status(&server))
    };
    let start = Instant::now();
    loop {
        if let Some(Message::FarmStatus { peers, .. }) = status().await.unwrap()
            && peers.iter().any(|(_, s)| {
                s.as_ref()
                    .is_some_and(|s| s.node_name == "worker" && s.accepting)
            })
        {
            break;
        }
        assert!(start.elapsed() < WAIT && worker_child.try_wait().unwrap().is_none());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cfg.remote_workspaces[0].workers = true;
    save(&client, &cfg);
    let mut auto = Command::new(CLI);
    auto.args(["remote", "--peer", "auto"]);
    let (code, stderr) = client_command(auto, &client, &member, &["check", "--release"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("warm=true") && stderr.contains("verified profile 5"),
        "{stderr}"
    );
    let Some(Message::FarmStatus { counters, .. }) = status().await.unwrap() else {
        panic!("missing coordinator status")
    };
    assert!(
        counters.iter().any(|(k, v)| k == "remote_ok" && *v > 0),
        "{counters:?} {stderr}"
    );
    drop(worker_job);
    worker_child.wait().unwrap();
    cfg.remote_workspaces[0].workers = false;
    save(&client, &cfg);
    let (code, stderr) = remote(&client, &member, &args);
    assert_eq!(code, 0, "{stderr}");
    let server_tree = fs::read_dir(server.join("remote-workspaces"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    interrupted_sync(&client, &root, addr.trim(), &server_tree).await;
    let (code, stderr) = remote(&client, &member, &args);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("sent 0 source blobs (0 bytes)") && stderr.contains("Fresh sample"),
        "{stderr}"
    );
    fs::write(member.join("message.txt"), "second edit").unwrap();
    let (code, stderr) = remote(&client, &member, &["build", "--release", "--bin", "sample"]);
    assert_eq!(code, 0, "{stderr}");
    let returned = capture::run(
        &mut Command::new(root.join("target/release/sample.exe")),
        WAIT,
        4096,
    )
    .unwrap();
    assert!(
        stderr.contains("sent 1 source blobs (11 bytes)"),
        "{stderr}"
    );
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
        .env("RUSTC", &rustc)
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
    fs::remove_file(member.join("obsolete.txt")).unwrap();
    cfg.remote_workspaces[0]
        .files
        .retain(|p| p != "app/obsolete.txt");
    save(&client, &cfg);
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("sent 0 source blobs (0 bytes)"), "{stderr}");
    assert!(!server_tree.join("workspace/app/obsolete.txt").exists());
    let shim = client.join("cargo-route/cargo.exe");
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    fs::copy(CLI, &shim).unwrap();
    fs::write(shim.with_file_name("install.json"), serde_json::to_vec(&serde_json::json!({"home":client,"cargo":root.join("missing-cargo.exe"),"crabfarm":CLI,"remote_build":true})).unwrap()).unwrap();
    let mut init = Command::new("git");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        init.env_remove(key);
    }
    assert!(
        capture::run(init.arg("init").arg(&root), WAIT, 4096)
            .unwrap()
            .status
            .success()
    );
    crabfarm::route::set_remote(&client, &root, "coordinator").unwrap();
    for action in ["build", "check", "test", "clippy"] {
        let (code, log) = client_command(Command::new(&shim), &client, &member, &[action]);
        assert_eq!(code, 0, "{action}: {log}");
        assert!(
            log.contains("coordinator")
                && log.contains("waiting")
                && log.contains("Remote Build ID:"),
            "{log}"
        );
    }
    for args in [
        &["fmt"][..],
        &["-C", "app", "check"],
        &["check", "--manifest-path=Cargo.toml"],
    ] {
        let (code, log) = client_command(Command::new(&shim), &client, &root, args);
        assert_eq!(code, 1, "{args:?}: {log}");
        assert!(log.contains("unsupported Cargo invocation"), "{log}");
    }
    concurrent_worktrees(&client, &root, &server, &mut cfg);
    let (code, log) = remote(&client, &member, &["test"]);
    assert_eq!(code, 0, "{log}");
    fs::write(member.join("src/main.rs"), "fn main() {\n let x = ;\n}\n").unwrap();
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_eq!(code, 101, "{stderr}");
    let expected = fs::canonicalize(member.join("src").join("main.rs")).unwrap();
    let expected = expected.to_string_lossy().replace('/', "\\");
    let expected = expected
        .strip_prefix(r"\\?\")
        .unwrap_or(&expected)
        .to_owned();
    assert!(
        stderr
            .replace('/', "\\")
            .to_lowercase()
            .contains(&format!("{}:2:", expected.to_lowercase())),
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
    workflows(&client, &root, &rustc, &mut cfg);
    registry(&client, &root, &mut cfg, &server_tree);
    tokio::time::timeout(
        Duration::from_secs(30),
        cancel_running(&client, &member, addr.trim()),
    )
    .await
    .unwrap();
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
        (listener, owner)
    });
    let (code, stderr) = remote(&client, &member, &["check"]);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("update") || stderr.contains("closed"),
        "{stderr}"
    );
    let (listener, owner) = older.await.unwrap();
    let dest = root.join("target/debug/sample.exe");
    let before = fs::read(&dest).unwrap();
    let interrupted = tokio::spawn(async move {
        let mut tls = transport::TlsContext::new(&owner).unwrap();
        tls.host_triple = "x86_64-pc-windows-msvc".into();
        let (tcp, _) = listener.accept().await.unwrap();
        let transport::Accepted::Peer { mut conn, .. } =
            transport::accept(&tls, &owner, tcp).await.unwrap()
        else {
            panic!()
        };
        let Some(Message::RemoteBuildProbe { profile }) = conn.recv().await.unwrap() else {
            panic!()
        };
        conn.send(&Message::RemoteBuildReady {
            profile,
            environment: BlobHash::of(b"test"),
        })
        .await
        .unwrap();
        assert!(matches!(
            conn.recv().await.unwrap(),
            Some(Message::RemoteBuildManifest { .. })
        ));
        conn.send(&Message::RemoteBuildMissing { hashes: vec![] })
            .await
            .unwrap();
        assert!(matches!(
            conn.recv().await.unwrap(),
            Some(Message::RemoteCargo(_))
        ));
        conn.send(&Message::RemoteStarted { id: 1 }).await.unwrap();
        conn.send(&Message::RemoteOutput {
            name: "sample.exe".into(),
            hash: BlobHash::of(b"partial"),
            contents: b"partial".to_vec(),
        })
        .await
        .unwrap();
    });
    assert_ne!(remote(&client, &member, &["build"]).0, 0);
    interrupted.await.unwrap();
    assert_eq!(before, fs::read(dest).unwrap());
}
