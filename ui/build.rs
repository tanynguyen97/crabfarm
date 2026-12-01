#[path = "src/build_channel.rs"]
mod build_channel;

use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

// Git is optional and must not hold up a build indefinitely.
fn git(root: &Path, args: &[&str]) -> Option<String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let output = stdout
            .read_to_end(&mut bytes)
            .ok()
            .and_then(|_| String::from_utf8(bytes).ok());
        let _ = sender.send(output);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    // A descendant can inherit stdout after Git exits. Never join an unbounded
    // pipe reader; missing output conservatively classifies the build as dev.
    let output = receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
        .flatten();
    if success { output } else { None }
}

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("Cargo manifest directory");
    let root = Path::new(&manifest).parent().expect("repository root");
    // Watch source additions/removals as well as changes outside the UI crate.
    println!("cargo:rerun-if-changed={}", root.display());
    // Linked worktrees keep their Git metadata outside the source directory.
    for kind in ["--git-dir", "--git-common-dir"] {
        if let Some(path) = git(root, &["rev-parse", "--path-format=absolute", kind]) {
            println!("cargo:rerun-if-changed={}", path.trim());
        }
    }
    let tags = git(root, &["tag", "--points-at", "HEAD"]);
    let status = git(root, &["status", "--porcelain", "--untracked-files=normal"]);
    let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo package version");
    let channel = build_channel::classify(&version, tags.as_deref(), status.as_deref());
    println!("cargo:rustc-env=CRABFARM_BUILD_CHANNEL={channel}");
    println!("cargo:rerun-if-changed=icons/tray.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("icons/tray.ico")
            .compile_for("crabfarm-ui")
            .expect("compile Windows executable crab icon");
    }
}
