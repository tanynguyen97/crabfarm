//! Clippy is a distinct local driver, never a rustc-equivalent remote job.
mod common;

use common::{Behavior, FakeNode};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn bounded(mut command: Command) -> crabfarm_platform::capture::Output {
    capture(&mut command, Duration::from_secs(120)).expect("capture Clippy probe")
}

fn capture(
    command: &mut Command,
    timeout: Duration,
) -> anyhow::Result<crabfarm_platform::capture::Output> {
    crabfarm_platform::capture::run(command, timeout, 4 * 1024 * 1024)
}

fn pipe_child(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--ignored", "--exact", "hold_probe_pipes"])
        .env("CRABFARM_TEST_PIPE_CHILD", mode);
    command
}

#[test]
#[ignore = "subprocess fixture for the capture timeout test"]
fn hold_probe_pipes() {
    match std::env::var("CRABFARM_TEST_PIPE_CHILD").as_deref() {
        Ok("parent") => {
            // Deliberately leave a descendant holding the captured handles.
            #[allow(clippy::zombie_processes)]
            let _child = pipe_child("descendant").spawn().unwrap();
        }
        Ok("descendant") => std::thread::sleep(Duration::from_secs(4)),
        _ => {}
    }
}

#[test]
fn capture_times_out_when_an_exited_child_leaves_pipes_open() {
    let Err(error) = capture(&mut pipe_child("parent"), Duration::from_secs(1)) else {
        panic!("inherited pipes exceeded the capture deadline");
    };
    assert_eq!(
        error.downcast_ref(),
        Some(&std::sync::mpsc::RecvTimeoutError::Timeout)
    );
}

fn command(program: &Path, work: &Path, home: &Path) -> Command {
    let mut c = Command::new(program);
    c.current_dir(work);
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("CARGO_")
            || name.starts_with("RUSTC")
            || name.starts_with("CLIPPY_")
            || name.starts_with("CRABFARM_")
            || name == "RUSTFLAGS"
        {
            c.env_remove(key);
        }
    }
    c.env("CRABFARM_HOME", home);
    c
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clippy_preserves_local_diagnostics_exit_and_configuration() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::env::var_os("CRABFARM_CLIPPY_EVIDENCE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| tmp.path().to_path_buf());
    std::fs::create_dir_all(&root).unwrap();
    let home = tmp.path().join("home");
    let work = common::make_crate(
        &root,
        "pub fn value() -> bool { if true { true } else { false } }\n",
    );
    let mut sysroot = Command::new("rustc");
    sysroot.args(["--print", "sysroot"]);
    let output = bounded(sysroot);
    assert!(output.status.success());
    let bin =
        std::path::PathBuf::from(String::from_utf8(output.stdout).unwrap().trim()).join("bin");
    let driver = bin.join(format!("clippy-driver{}", std::env::consts::EXE_SUFFIX));
    let rustc = bin.join(format!("rustc{}", std::env::consts::EXE_SUFFIX));
    assert!(driver.is_file(), "install the pinned clippy component");
    let node = FakeNode::start(&home, vec![Behavior::RunLocal]).await;
    let args = [
        "--crate-name=probe",
        "--crate-type=lib",
        "--edition=2024",
        "--emit=dep-info,metadata",
        "--out-dir=out",
        "--error-format=json",
        "src/lib.rs",
    ];
    for (case, lint, env_args, source, config) in [
        (
            "warning",
            "-Wclippy::needless_bool",
            "",
            "pub fn value() -> bool { if true { true } else { false } }",
            "",
        ),
        (
            "denied",
            "-Dclippy::needless_bool",
            "",
            "pub fn value() -> bool { if true { true } else { false } }",
            "",
        ),
        (
            "env-denied",
            "-Aclippy::needless_bool",
            "-Dclippy::needless_bool__CLIPPY_HACKERY__",
            "pub fn value() -> bool { if true { true } else { false } }",
            "",
        ),
        (
            "config-low",
            "-Dclippy::too_many_arguments",
            "",
            "pub fn value(a: u8, b: u8) -> u8 { a + b }",
            "too-many-arguments-threshold = 1",
        ),
        (
            "config-high",
            "-Dclippy::too_many_arguments",
            "",
            "pub fn value(a: u8, b: u8) -> u8 { a + b }",
            "too-many-arguments-threshold = 3",
        ),
    ] {
        std::fs::write(work.join("src/lib.rs"), source).unwrap();
        std::fs::write(work.join("clippy.toml"), config).unwrap();
        let mut direct = command(&driver, &work, &home);
        direct
            .args(args)
            .arg(lint)
            .env("CLIPPY_CONF_DIR", &work)
            .env("CLIPPY_ARGS", env_args);
        let local = bounded(direct);
        let mut wrapped = command(Path::new(common::BIN), &work, &home);
        wrapped
            .arg(&driver)
            .args(args)
            .arg(lint)
            .env("CLIPPY_CONF_DIR", &work)
            .env("CLIPPY_ARGS", env_args);
        let actual = bounded(wrapped);
        assert_eq!(actual.status.code(), local.status.code(), "{case}");
        assert_eq!(actual.stdout, local.stdout, "{case}");
        assert_eq!(actual.stderr, local.stderr, "{case}");
        let denied = matches!(case, "denied" | "env-denied" | "config-low");
        assert_eq!(
            local.status.success(),
            !denied,
            "{case}: {}",
            String::from_utf8_lossy(&local.stderr)
        );
        if case != "config-high" {
            let diagnostic = if case == "config-low" {
                "clippy::too_many_arguments"
            } else {
                "clippy::needless_bool"
            };
            assert!(
                String::from_utf8_lossy(&local.stderr).contains(diagnostic),
                "{case}"
            );
        }
        std::fs::write(root.join(format!("{case}.stderr.jsonl")), &actual.stderr).unwrap();
        std::fs::write(
            root.join(format!("{case}.exit")),
            actual.status.code().unwrap().to_string(),
        )
        .unwrap();
        if case == "denied" {
            let mut plain = command(&rustc, &work, &home);
            plain.args(args).arg(lint);
            let plain = bounded(plain);
            assert!(plain.status.success(), "plain rustc negative control");
            assert!(!String::from_utf8_lossy(&plain.stderr).contains("needless_bool"));
        }
    }
    assert_eq!(
        node.submitted(),
        0,
        "Clippy must never become a rustc Submit"
    );
}
