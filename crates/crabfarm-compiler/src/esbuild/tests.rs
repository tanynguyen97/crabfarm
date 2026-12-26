use super::run::{finish_writer, publish_atomic, run_bounded, spawn_writer};
use super::*;
use std::path::PathBuf;
use std::time::Instant;

fn request<'a>(source: &'a Path, output: &'a Path) -> Transform<'a> {
    Transform {
        source,
        loader: Loader::Tsx,
        target: Target::Es(2020),
        inline_sourcemap: true,
        output,
    }
}

#[test]
fn target_accepts_only_ecmascript_levels() {
    assert_eq!(Target::parse("esnext").unwrap(), Target::Esnext);
    assert_eq!(Target::parse("es2015").unwrap().flag_value(), "es2015");
    assert_eq!(Target::parse("es2024").unwrap().flag_value(), "es2024");
    for bad in [
        "es5",
        "es2014",
        "es2099",
        "chrome100",
        "es2020,chrome90",
        "ES2020",
        "",
        "es20x0",
    ] {
        assert!(Target::parse(bad).is_err(), "{bad} must be rejected");
    }
}

#[test]
fn loader_parses_the_four_names_only() {
    for (text, loader) in [
        ("js", Loader::Js),
        ("jsx", Loader::Jsx),
        ("ts", Loader::Ts),
        ("tsx", Loader::Tsx),
    ] {
        assert_eq!(Loader::parse(text), Some(loader));
        assert_eq!(loader.as_str(), text);
    }
    for bad in ["css", "json", "TS", "", "ts --bundle"] {
        assert_eq!(Loader::parse(bad), None);
    }
}

#[test]
fn arguments_are_the_fixed_transform_set() {
    let src = Path::new("a.tsx");
    let out = Path::new("a.js");
    let mut r = request(src, out);
    assert_eq!(
        transform_args(&r, "a.tsx"),
        [
            "--loader=tsx",
            "--target=es2020",
            "--sourcefile=a.tsx",
            "--color=false",
            "--sourcemap=inline"
        ]
    );
    r.inline_sourcemap = false;
    r.target = Target::Esnext;
    r.loader = Loader::Js;
    let args = transform_args(&r, "x y.js");
    assert_eq!(args.len(), 4);
    assert!(args.iter().all(|a| a.starts_with("--")));
    assert!(
        !args
            .iter()
            .any(|a| a.contains("bundle") || a.contains("sourcemap"))
    );
    // The file name travels inside one attached argument, never as its own.
    assert!(args.contains(&"--sourcefile=x y.js".to_string()));
}

#[test]
fn tool_pin_is_validated() {
    let abs = std::env::current_exe().unwrap();
    let hash = "0".repeat(64);
    assert!(TrustedTool::new(&abs, "0.25.12", &hash).is_ok());
    assert!(TrustedTool::new(Path::new("esbuild"), "0.25.12", &hash).is_err());
    assert!(TrustedTool::new(&abs, "", &hash).is_err());
    assert!(TrustedTool::new(&abs, "0.25 12", &hash).is_err());
    assert!(TrustedTool::new(&abs, "0.25.12", &"A".repeat(64)).is_err());
    assert!(TrustedTool::new(&abs, "0.25.12", &"0".repeat(63)).is_err());
}

#[test]
fn a_binary_with_the_wrong_hash_is_never_executed() {
    // The current test executable is a real program; its hash is not zero, so
    // verification must stop at the hash and not run it.
    let tool = TrustedTool::new(
        &std::env::current_exe().unwrap(),
        "0.25.12",
        &"0".repeat(64),
    )
    .unwrap();
    let error = tool.verify().unwrap_err().to_string();
    assert!(error.contains("content hash mismatch"), "{error}");
}

#[test]
fn publish_replaces_atomically_and_leaves_no_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.js");
    std::fs::write(&out, "old").unwrap();
    publish_atomic(&out, b"new").unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), b"new");
    // Empty content is a legitimate result.
    publish_atomic(&out, b"").unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), b"");
    let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(names.len(), 1, "no temporary file may remain");
}

#[test]
fn failed_publish_keeps_the_target_and_removes_the_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    // A directory cannot be replaced by a file: the rename fails.
    let out = dir.path().join("out.js");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("keep"), "x").unwrap();
    assert!(publish_atomic(&out, b"new").is_err());
    assert!(out.join("keep").exists());
    let entries = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(entries, 1, "temporary file must be removed");
}

#[test]
fn output_must_not_overwrite_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.ts");
    std::fs::write(&src, "let a = 1").unwrap();
    let error = check_paths(&request(&src, &src), &tool_path())
        .unwrap_err()
        .to_string();
    assert!(error.contains("overwrite the source"), "{error}");
    assert!(check_paths(&request(&src, &dir.path().join("a.js")), &tool_path()).is_ok());
    assert!(
        check_paths(
            &request(&src, &dir.path().join("missing").join("a.js")),
            &tool_path()
        )
        .is_err()
    );
}

#[cfg(windows)]
fn sleeper() -> Command {
    let mut c = Command::new("ping");
    c.args(["-n", "6", "127.0.0.1"]);
    c
}
#[cfg(not(windows))]
fn sleeper() -> Command {
    let mut c = Command::new("sleep");
    c.arg("5");
    c
}

#[test]
fn a_slow_child_is_killed_at_the_timeout() {
    let started = Instant::now();
    let error = match run_bounded(sleeper(), None, Duration::from_millis(300), 1024, 1024) {
        Err(e) => e,
        Ok(_) => panic!("must time out"),
    };
    assert!(error.downcast_ref::<TimedOut>().is_some(), "{error:#}");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "must not wait for the child"
    );
}

#[cfg(windows)]
fn echo_stdin() -> Command {
    let mut c = Command::new("findstr");
    c.arg("^");
    c
}
#[cfg(not(windows))]
fn echo_stdin() -> Command {
    Command::new("cat")
}

#[test]
fn stdin_reaches_the_child_and_stdout_comes_back() {
    let out = run_bounded(
        echo_stdin(),
        Some(b"hello\n".to_vec()),
        Duration::from_secs(20),
        1024,
        1024,
    )
    .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello");
}

#[test]
fn oversized_tool_output_is_an_error_not_a_truncated_result() {
    let error = match run_bounded(
        echo_stdin(),
        Some(vec![b'a'; 5000]),
        Duration::from_secs(20),
        100,
        1024,
    ) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("must fail"),
    };
    assert!(error.contains("exceeds"), "{error}");
}

fn tool_path() -> PathBuf {
    std::env::current_exe().unwrap()
}

#[test]
fn source_reads_are_capped_even_when_the_size_is_unknown() {
    assert_eq!(read_capped(&b"abc"[..], 3).unwrap(), b"abc");
    assert!(read_capped(&b"abcd"[..], 3).is_err());
    // An endless reader (a file that keeps growing) must stop at the cap.
    let error = read_capped(std::io::repeat(b'a'), 1000)
        .unwrap_err()
        .to_string();
    assert!(error.contains("larger than 1000"), "{error}");
}

#[test]
fn identify_requires_an_absolute_path() {
    let error = identify(Path::new("esbuild")).unwrap_err().to_string();
    assert!(error.contains("must be absolute"), "{error}");
}

#[test]
fn output_must_not_overwrite_the_tool() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.ts");
    std::fs::write(&src, "let a = 1").unwrap();
    let tool = dir.path().join("esbuild-fake");
    std::fs::write(&tool, "x").unwrap();
    let error = check_paths(&request(&src, &tool), &tool)
        .unwrap_err()
        .to_string();
    assert!(error.contains("overwrite the tool"), "{error}");
}

#[cfg(unix)]
#[test]
fn output_aliasing_the_source_through_a_link_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.ts");
    std::fs::write(&src, "let a = 1").unwrap();
    let sym = dir.path().join("sym.js");
    std::os::unix::fs::symlink(&src, &sym).unwrap();
    let hard = dir.path().join("hard.js");
    std::fs::hard_link(&src, &hard).unwrap();
    for out in [&sym, &hard] {
        let error = check_paths(&request(&src, out), &tool_path())
            .unwrap_err()
            .to_string();
        assert!(error.contains("overwrite the source"), "{error}");
    }
}

#[cfg(windows)]
#[test]
fn output_naming_the_source_with_different_case_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.ts");
    std::fs::write(&src, "let a = 1").unwrap();
    let upper = dir.path().join("A.TS");
    assert!(check_paths(&request(&src, &upper), &tool_path()).is_err());
}

const ROLE: &str = "CRABFARM_ESBUILD_TEST_ROLE";
const HELPER: &str = "esbuild::tests::helper_role";

/// Not a test of its own: the child processes of the next test are this test
/// binary running just this function, so the scenario is portable. `holder`
/// starts a `sleeper` that keeps only the inherited stdin pipe (its output goes
/// to the null device, so the readers are not the ones that block) and exits.
// The sleeper is left running on purpose: it is the descendant under test and
// belongs to the process tree the caller kills.
#[allow(clippy::zombie_processes)]
#[test]
fn helper_role() {
    match std::env::var(ROLE).as_deref() {
        Ok("holder") => {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", HELPER, "--nocapture", "--test-threads=1"])
                .env(ROLE, "sleeper")
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
        }
        Ok("sleeper") => std::thread::sleep(Duration::from_secs(10)),
        _ => {}
    }
}

fn helper(role: &str) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", HELPER, "--nocapture", "--test-threads=1"])
        .env(ROLE, role);
    c
}

#[test]
fn a_descendant_that_outlives_the_child_cannot_defeat_the_deadline() {
    let started = Instant::now();
    // Covers the whole bound end to end. On Windows the descendant also inherits
    // the output pipes, so the reader deadline is what fires here; the stdin
    // writer bound is covered by the writer test below.
    let result = run_bounded(
        helper("holder"),
        Some(vec![b'x'; 8 * 1024 * 1024]),
        Duration::from_millis(1500),
        64 * 1024,
        64 * 1024,
    );
    let error = match result {
        Err(e) => e,
        Ok(_) => panic!("a blocked stdin writer must time out"),
    };
    assert!(error.downcast_ref::<TimedOut>().is_some(), "{error:#}");
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "must not wait for the descendant"
    );
}
#[test]
fn a_child_that_stops_reading_early_still_reports_its_status() {
    // `cmd /C exit 3` / `sh -c 'exit 3'` ignore stdin: the write ends in a
    // broken pipe, which is not an error of its own.
    #[cfg(windows)]
    let cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "exit 3"]);
        c
    };
    #[cfg(not(windows))]
    let cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", "exit 3"]);
        c
    };
    let out = run_bounded(
        cmd,
        Some(vec![b'x'; 8 * 1024 * 1024]),
        Duration::from_secs(20),
        1024,
        1024,
    )
    .unwrap();
    assert_eq!(out.status.code(), Some(3));
}

#[test]
fn a_stdin_writer_blocked_on_a_silent_reader_hits_the_deadline() {
    // The helper never reads its stdin, so an 8 MiB write blocks for as long as
    // it lives; only the writer is involved, no output pipe is read at all.
    let mut cmd = helper("sleeper");
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().unwrap();
    let started = Instant::now();
    let timeout = Duration::from_millis(400);
    let writer = spawn_writer(child.stdin.take().unwrap(), vec![b'x'; 8 * 1024 * 1024]);
    let result = finish_writer(&writer, started + timeout, timeout);
    let elapsed = started.elapsed();
    let _ = child.kill();
    let _ = child.wait();
    let error = result.unwrap_err();
    assert!(error.downcast_ref::<TimedOut>().is_some(), "{error:#}");
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
}

#[test]
fn a_writer_that_ends_in_a_broken_pipe_is_not_an_error() {
    let mut cmd = helper("");
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().unwrap();
    let writer = spawn_writer(child.stdin.take().unwrap(), vec![b'x'; 8 * 1024 * 1024]);
    let _ = child.wait(); // exits at once without reading
    let timeout = Duration::from_secs(20);
    finish_writer(&writer, Instant::now() + timeout, timeout).unwrap();
}
