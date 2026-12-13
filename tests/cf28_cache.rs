//! CF-28 end to end: the compile cache (DESIGN section 16). Real nodes (child
//! processes of the built binary, loopback only, mDNS off) build `tests/fixture`
//! through `crabfarm cargo` and the cache serves what a build already made.
//!
//! Safety (owner PC): everything binds 127.0.0.1 only; every child has a
//! timeout; only the PIDs started here are killed. The tests run one at a
//! time (a shared lock), so the machine never carries more than one farm.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_crabfarm");

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn spawn_tree(cmd: &mut Command) -> Child {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().expect("spawn")
}

fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // SAFETY: signals the process group this test created for `child`.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

struct Proc {
    child: Child,
}

impl Drop for Proc {
    fn drop(&mut self) {
        kill_tree(&mut self.child);
    }
}

struct Output {
    ok: bool,
    stdout: String,
    stderr: String,
}

fn crabfarm(home: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env("CRABFARM_HOME", home);
    for v in [
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_TARGET_DIR",
        "CRABFARM_LOG",
    ] {
        c.env_remove(v);
    }
    c
}

fn run(mut cmd: Command, secs: u64) -> Output {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_tree(&mut cmd);
    let mut out = child.stdout.take().expect("stdout");
    let mut err = child.stderr.take().expect("stderr");
    let t_out = std::thread::spawn(move || {
        let mut s = Vec::new();
        std::io::Read::read_to_end(&mut out, &mut s).ok();
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = Vec::new();
        std::io::Read::read_to_end(&mut err, &mut s).ok();
        s
    });
    let deadline = Instant::now() + Duration::from_secs(secs);
    let status = loop {
        if let Some(s) = child.try_wait().expect("wait") {
            break Some(s);
        }
        if Instant::now() >= deadline {
            kill_tree(&mut child);
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stdout = String::from_utf8_lossy(&t_out.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&t_err.join().unwrap_or_default()).into_owned();
    assert!(
        status.is_some(),
        "command timed out after {secs}s\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    Output {
        ok: status.is_some_and(|s| s.success()),
        stdout,
        stderr,
    }
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    l.local_addr().expect("addr").port()
}

fn node_log(home: &Path) -> String {
    let text = std::fs::read_to_string(home.join("logs").join("node.log")).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("mkdir");
    for e in std::fs::read_dir(from).expect("read_dir") {
        let e = e.expect("entry");
        let dest = to.join(e.file_name());
        if e.file_type().expect("type").is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), &dest).expect("copy");
        }
    }
}

/// A node's data directory, port and the process once started.
struct Node {
    home: PathBuf,
    port: u16,
    _proc: Option<Proc>,
}

fn write_config(home: &Path, name: &str, port: u16, peer_port: u16, extra: &str) {
    std::fs::create_dir_all(home).expect("home");
    let text = format!(
        "node_name = \"{name}\"\nlisten = \"127.0.0.1:{port}\"\npeers = [\"127.0.0.1:{peer_port}\"]\nmdns = false\nslots = 4\nauto_install = false\n{extra}\n"
    );
    std::fs::write(home.join("config.toml"), text).expect("config");
}

fn start_node(home: &Path) -> Proc {
    let mut c = crabfarm(home);
    c.arg("node")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let p = Proc {
        child: c.spawn().expect("spawn node"),
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while !home.join("ipc.port").exists() {
        assert!(
            Instant::now() < deadline,
            "node did not start; log:\n{}",
            node_log(home)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    p
}

fn status(home: &Path) -> String {
    let mut c = crabfarm(home);
    c.arg("status");
    run(c, 20).stdout
}

/// One node with a farm of its own (the peer entry points at a closed port).
fn single_node(root: &Path, extra: &str) -> Node {
    let home = root.join("home1");
    let (port, dead) = (free_port(), free_port());
    write_config(&home, "node-one", port, dead, extra);
    let mut c = crabfarm(&home);
    c.args(["farm", "create", "--name", "node-one"]);
    assert!(run(c, 60).ok, "farm create failed");
    let proc = start_node(&home);
    Node {
        home,
        port,
        _proc: Some(proc),
    }
}

/// Two nodes in one farm; `extra1` and `extra2` are their config lines.
fn two_nodes(root: &Path, extra1: &str, extra2: &str) -> (Node, Node) {
    let (home1, home2) = (root.join("home1"), root.join("home2"));
    let (p1, p2) = (free_port(), free_port());
    write_config(&home1, "node-one", p1, p2, extra1);
    write_config(&home2, "node-two", p2, p1, extra2);
    let mut c = crabfarm(&home1);
    c.args(["farm", "create", "--name", "node-one"]);
    assert!(run(c, 60).ok, "farm create failed");
    let proc1 = start_node(&home1);
    let mut c = crabfarm(&home1);
    c.args(["farm", "invite", "--addr"])
        .arg(format!("127.0.0.1:{p1}"));
    let invite = run(c, 30);
    assert!(invite.ok, "farm invite failed: {}", invite.stderr);
    let mut c = crabfarm(&home2);
    c.args(["farm", "join", invite.stdout.trim(), "--name", "node-two"]);
    let join = run(c, 60);
    assert!(join.ok, "farm join failed: {}", join.stderr);
    let proc2 = start_node(&home2);
    for home in [&home1, &home2] {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !status(home).contains("1 of 1 peers online") {
            assert!(
                Instant::now() < deadline,
                "peers never connected\nnode one log:\n{}\nnode two log:\n{}",
                node_log(&home1),
                node_log(&home2)
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    (
        Node {
            home: home1,
            port: p1,
            _proc: Some(proc1),
        },
        Node {
            home: home2,
            port: p2,
            _proc: Some(proc2),
        },
    )
}

fn cargo_build_command(home: &Path, work: &Path, target: &Path) -> Command {
    let mut c = crabfarm(home);
    c.args([
        "cargo",
        "build",
        "--release",
        "--color",
        "never",
        "--manifest-path",
    ])
    .arg(work.join("Cargo.toml"))
    .env("CARGO_TARGET_DIR", target)
    .env("CARGO_NET_OFFLINE", "true")
    // These fixture builds test crabfarm's cache, not a machine-local cache.
    // crabfarm cargo installs itself as the outer wrapper. Explicitly disable
    // both sources of an inner wrapper, including Cargo's [env] configuration:
    // an inner cache can otherwise replay a proc macro's untracked file read.
    .env("RUSTC_WRAPPER", "")
    .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "");
    c
}

fn cargo_build_report(home: &Path, work: &Path, target: &Path) -> Output {
    let mut cmd = cargo_build_command(home, work, target);
    cmd.env_remove("CRABFARM_BUILD_REPORT");
    if std::env::var_os("CRABFARM_COMPARE_FIXTURE").is_some() {
        cmd.env("CARGO_BUILD_JOBS", "2");
    }
    let built = run(cmd, 150);
    assert!(built.ok, "build failed: {}", built.stderr);
    built
}

fn print_report(label: &str, built: &Output) {
    if std::env::var_os("CRABFARM_COMPARE_FIXTURE").is_some()
        && let Some((_, report)) = built.stderr.split_once("crabfarm build report: ")
    {
        println!("{label}: {report}");
    }
}

fn cargo_build(home: &Path, work: &Path, target: &Path) -> Output {
    run(cargo_build_command(home, work, target), 150)
}

#[test]
fn fixture_build_explicitly_disables_both_inner_wrapper_sources() {
    let command = cargo_build_command(Path::new("home"), Path::new("work"), Path::new("target"));
    for name in ["RUSTC_WRAPPER", crabfarm::cargo_cmd::INNER_WRAPPER_ENV] {
        assert!(
            command.get_envs().any(|(key, value)| {
                key == name && value.is_some_and(std::ffi::OsStr::is_empty)
            }),
            "fixture build must explicitly disable {name}, not inherit it or allow Cargo [env] to restore it"
        );
    }
}

fn build_ok(n: &Node, work: &Path, target: &Path) -> Output {
    let b = cargo_build(&n.home, work, target);
    assert!(
        b.ok,
        "build failed\nstdout:\n{}\nstderr:\n{}\nlog:\n{}",
        b.stdout,
        b.stderr,
        node_log(&n.home)
    );
    b
}

/// What `crabfarm status` says about the compile cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cache {
    local: u64,
    farm: u64,
    misses: u64,
    stored: u64,
    served: u64,
    unusable: u64,
}

/// The count before `local results not cached` in the cache line (CF-28,
/// DESIGN section 16). Panics when the line has no such count.
fn not_cached(home: &Path) -> u64 {
    let st = status(home);
    let line = st
        .lines()
        .find(|l| l.starts_with("compile cache:"))
        .unwrap_or_else(|| panic!("no compile cache line in status:\n{st}"));
    let head = line
        .split(" local results not cached")
        .next()
        .filter(|h| h.len() < line.len())
        .unwrap_or_else(|| panic!("no `local results not cached` in: {line}"));
    head.rsplit([' ', ','])
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no count before it: {line}"))
}

fn cache(home: &Path) -> Cache {
    let st = status(home);
    let line = st
        .lines()
        .find(|l| l.starts_with("compile cache:"))
        .unwrap_or_else(|| panic!("no compile cache line in status:\n{st}"));
    let tokens: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || "(),:".contains(c))
        .filter(|t| !t.is_empty())
        .collect();
    let before = |word: &str| -> u64 {
        let i = tokens
            .iter()
            .position(|t| *t == word)
            .unwrap_or_else(|| panic!("no `{word}` in: {line}"));
        tokens[i - 1].parse().unwrap_or_else(|_| panic!("{line}"))
    };
    Cache {
        local: before("local"),
        farm: before("farm"),
        misses: before("misses"),
        stored: before("stored"),
        served: before("served"),
        unusable: before("unusable"),
    }
}

fn remote_ok(home: &Path) -> u64 {
    let st = status(home);
    st.lines()
        .find_map(|l| {
            let rest = l.strip_prefix("jobs: ")?;
            rest.split(',')
                .find_map(|p| p.trim().strip_suffix(" remote ok")?.parse().ok())
        })
        .unwrap_or_else(|| panic!("no jobs line in status:\n{st}"))
}

fn timing_counters(home: &Path) -> BTreeMap<String, u64> {
    let Some(crabfarm::proto::Message::FarmStatus { counters, .. }) =
        crabfarm::cargo_cmd::query_status(home)
    else {
        panic!("expected authenticated node status");
    };
    counters.into_iter().collect()
}

fn timing_delta(before: &BTreeMap<String, u64>, after: &BTreeMap<String, u64>, key: &str) -> u64 {
    assert!(before.contains_key("timing.instance"));
    assert_eq!(before.get("timing.instance"), after.get("timing.instance"));
    after
        .get(key)
        .copied()
        .unwrap_or_default()
        .checked_sub(before.get(key).copied().unwrap_or_default())
        .unwrap_or_else(|| panic!("counter decreased: {key}"))
}

/// Hash of every `.rlib`, `.rmeta` and `.d` the build left in the target
/// directory (the unit directories differ between cargo versions, so the whole
/// tree is walked), keyed by the path below it.
fn outputs(target: &Path) -> BTreeMap<String, String> {
    let root = target.join("release");
    let mut m = BTreeMap::new();
    for p in walkdir_files(&root) {
        let name = p.to_string_lossy().into_owned();
        if [".rlib", ".rmeta", ".d"].iter().any(|x| name.ends_with(x)) {
            let rel = p
                .strip_prefix(&root)
                .expect("below root")
                .to_string_lossy()
                .replace('\\', "/");
            m.insert(
                rel,
                blake3::hash(&std::fs::read(&p).expect("read"))
                    .to_hex()
                    .to_string(),
            );
        }
    }
    assert!(
        !m.is_empty(),
        "the build left no outputs under {}",
        root.display()
    );
    m
}

fn run_app(target: &Path) -> String {
    let exe = target
        .join("release")
        .join(if cfg!(windows) { "app.exe" } else { "app" });
    let o = run(Command::new(exe), 30);
    assert!(o.ok, "the app failed to run");
    o.stdout
}

fn wipe(target: &Path) {
    // `cargo clean` of this target directory, without a cargo run that could
    // reach for the network.
    std::fs::remove_dir_all(target).expect("clean target");
}

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    work: PathBuf,
    target: PathBuf,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().to_path_buf();
    let work = root.join("work");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixture"),
        &work,
    );
    Fixture {
        target: root.join("target"),
        _tmp: tmp,
        root,
        work,
    }
}

/// The fixture crates that are cacheable libraries: core_lib (uses the proc
/// macro of derive_mac), derive_mac (proc macro), util and embed. `embed` bakes
/// in its manifest dir, so a peer's result is always tainted and it only ever
/// runs locally; no proc macro is in its closure, so its local result is
/// cached anyway (section 16).
const ELIGIBLE: u64 = 4;
/// Of those, the ones that build on a peer.
const REMOTE_PROVEN: u64 = 3;

/// Two nodes where the first sends its eligible jobs to the second, so every
/// crate that can has a remote result (stored by both nodes).
fn proving_farm(f: &Fixture) -> (Node, Node) {
    two_nodes(
        &f.root,
        "local_slots = 1\nprefer_remote = true",
        "local_slots = 2",
    )
}

fn app_text(work: &Path) -> String {
    format!(
        "answer=42 generated=from-build-script\nembedded-manifest-dir={}\nbuilt=yes\n",
        work.join("embed").to_string_lossy()
    )
}

/// A build, `cargo clean`, the same build again: every eligible crate comes
/// from the cache, the files are identical, the app runs and the warnings are
/// replayed. Jobs that ran on the peer were stored by BOTH nodes.
#[test]
fn a_clean_rebuild_is_served_from_the_cache() {
    let _g = serial();
    let f = fixture();
    // Optional fixed, light baseline. Same project, target directory, compiler
    // and Cargo job limit for both placements; only their crabfarm caches differ.
    if std::env::var_os("CRABFARM_COMPARE_FIXTURE").is_some() {
        let local_root = f.root.join("local-only");
        let local = single_node(&local_root, "local_slots = 1");
        for label in ["local cold", "local warm"] {
            let build = cargo_build_report(&local.home, &f.work, &f.target);
            assert_eq!(run_app(&f.target), app_text(&f.work));
            print_report(label, &build);
            wipe(&f.target);
        }
        assert_eq!(remote_ok(&local.home), 0);
    }
    let (n1, n2) = two_nodes(
        &f.root,
        "local_slots = 1\nprefer_remote = true",
        "local_slots = 2",
    );

    // Placement evidence probe: read aggregate counters from the real node
    // over authenticated IPC. Use sample counts, independent of clock speed.
    let before = timing_counters(&n1.home);
    let b1 = cargo_build_report(&n1.home, &f.work, &f.target);
    let cold = timing_counters(&n1.home);
    let cold_delta = |key| timing_delta(&before, &cold, key);
    assert_eq!(cold_delta("timing.accepted.jobs"), cold_delta("remote_ok"));
    assert!(cold_delta("timing.accepted.compiler.samples") >= 3);
    // `embed` reaches the peer, trips the sandbox-path guard and runs locally.
    assert!(cold_delta("timing.unused.jobs") >= 1);
    assert!(cold_delta("timing.local_retry.samples") >= 1);
    assert_eq!(cold_delta("cache_hit_local"), 0);
    assert_eq!(cold_delta("cache_hit_farm"), 0);
    assert!(b1.stderr.contains("deliberately_unused"));
    for label in [
        "build report: Cargo wall time",
        "input preparation:",
        "cache lookup:",
        "accepted remote: connection:",
        "accepted remote: reservation wait:",
        "accepted remote: upload:",
        "accepted remote: compiler:",
        "accepted remote: output transfer:",
        "unused remote: sandbox preparation:",
        "local retry:",
        "SandboxPathInOutput 1",
    ] {
        assert!(b1.stderr.contains(label), "missing {label}: {}", b1.stderr);
    }
    let reports = n1.home.join("build-reports");
    assert!(
        std::fs::read_dir(&reports).unwrap().any(|entry| {
            std::fs::read_to_string(entry.unwrap().path())
                .is_ok_and(|text| text.contains("accepted remote: compiler:"))
        }),
        "default build report was not saved"
    );
    print_report("remote cold", &b1);
    let first = outputs(&f.target);
    assert_eq!(run_app(&f.target), app_text(&f.work));
    let c1 = cache(&n1.home);
    let remote1 = remote_ok(&n1.home);
    assert!(remote1 >= 3, "the first build should use the peer");
    assert_eq!((c1.local, c1.farm), (0, 0), "nothing to hit yet: {c1:?}");
    assert!(c1.misses >= ELIGIBLE, "{c1:?}");
    assert!(
        c1.stored >= ELIGIBLE,
        "every eligible crate is stored: {c1:?}"
    );
    // The executing node kept what it built (peers keep the entries of jobs
    // they executed).
    let c2 = cache(&n2.home);
    assert!(c2.stored >= 3, "the peer stored its jobs: {c2:?}");

    wipe(&f.target);
    let b2 = cargo_build_report(&n1.home, &f.work, &f.target);
    let warm = timing_counters(&n1.home);
    let warm_delta = |key| timing_delta(&cold, &warm, key);
    assert!(warm_delta("cache_hit_local") >= ELIGIBLE);
    assert!(warm_delta("timing.cache_replay.samples") >= ELIGIBLE);
    for key in [
        "timing.accepted.jobs",
        "timing.accepted.compiler.samples",
        "timing.unused.jobs",
        "timing.unused.compiler.samples",
        "timing.local_retry.samples",
    ] {
        assert_eq!(warm_delta(key), 0, "warm replay polluted {key}");
    }
    assert!(b2.stderr.contains("cache replay:"), "{}", b2.stderr);
    assert!(
        !b2.stderr.contains("accepted remote: compiler:"),
        "{}",
        b2.stderr
    );
    print_report("remote warm", &b2);
    let c1b = cache(&n1.home);
    assert!(
        c1b.local >= ELIGIBLE,
        "all eligible crates should be local hits: {c1b:?}\n{}",
        b2.stderr
    );
    // Nothing misses again: `embed` ran locally, needs no special rule (no proc
    // macro runs while it compiles) and was kept.
    assert_eq!(
        c1b.misses,
        c1.misses,
        "no crate may miss: {c1b:?}
{}",
        node_log(&n1.home)
    );
    assert_eq!(remote_ok(&n1.home), remote1, "no job went to the peer");
    // The same files, byte for byte, and the same program.
    assert_eq!(outputs(&f.target), first, "restored outputs differ");
    assert_eq!(run_app(&f.target), app_text(&f.work));
    // Warnings come back like from a real run: client paths, from the cache.
    assert!(b2.stderr.contains("deliberately_unused"), "{}", b2.stderr);
    assert!(
        b2.stderr.contains(&format!(
            "core_lib{}src{}lib.rs",
            std::path::MAIN_SEPARATOR,
            std::path::MAIN_SEPARATOR
        )),
        "{}",
        b2.stderr
    );
    // And cargo is satisfied: a third build recompiles nothing.
    let b3 = cargo_build_report(&n1.home, &f.work, &f.target);
    assert!(b3.stderr.contains("no timed stages"), "{}", b3.stderr);
    assert!(!b3.stderr.contains("Compiling"), "{}", b3.stderr);
    let history = n1.home.join("build-reports/history.json");
    let saved = std::fs::read(&history).unwrap();
    let mut disabled = cargo_build_command(&n1.home, &f.work, &f.target);
    disabled.env("CRABFARM_BUILD_REPORT", "0");
    let disabled = run(disabled, 150);
    assert!(disabled.ok, "{}", disabled.stderr);
    assert!(!disabled.stderr.contains("crabfarm build report:"));
    assert_eq!(std::fs::read(&history).unwrap(), saved);
    // Report persistence failure must not turn a successful Cargo run into failure.
    std::fs::remove_file(&history).unwrap();
    std::fs::create_dir(&history).unwrap();
    let printed = cargo_build_report(&n1.home, &f.work, &f.target);
    assert!(printed.stderr.contains("history could not be saved"));
    let _ = n1.port;
}

/// Node A builds (everything runs on A); node B, another data directory but the
/// same client paths, builds the same workspace: its jobs are farm hits, served
/// by A, and B keeps them for next time.
#[test]
fn a_second_node_gets_the_first_nodes_results() {
    let _g = serial();
    let f = fixture();
    // A sends its jobs to B (remote results are safe by construction, so
    // both keep them); then B forgets everything and has to ask A.
    let (a, b) = proving_farm(&f);

    build_ok(&a, &f.work, &f.target);
    let first = outputs(&f.target);
    let ca = cache(&a.home);
    assert!(ca.stored >= ELIGIBLE, "{ca:?}");
    assert!(
        cache(&b.home).stored >= REMOTE_PROVEN,
        "B kept what it executed"
    );
    let mut c = crabfarm(&b.home);
    c.args(["cache", "clear"]);
    assert!(run(c, 20).ok);

    wipe(&f.target);
    build_ok(&b, &f.work, &f.target);
    let cb = cache(&b.home);
    assert!(
        cb.farm >= ELIGIBLE,
        "B should get its libraries from A: {cb:?}\nB log:\n{}",
        node_log(&b.home)
    );
    assert_eq!(cb.local, 0, "{cb:?}");
    assert_eq!(remote_ok(&b.home), 0);
    assert!(cache(&a.home).served >= ELIGIBLE, "{:?}", cache(&a.home));
    assert_eq!(outputs(&f.target), first, "files from the farm differ");
    assert_eq!(run_app(&f.target), app_text(&f.work));

    // B kept what it fetched: the next clean build is local to B.
    wipe(&f.target);
    build_ok(&b, &f.work, &f.target);
    let cb2 = cache(&b.home);
    assert!(cb2.local >= ELIGIBLE, "{cb2:?}");
    assert_eq!(cb2.farm, cb.farm, "no second trip to the farm: {cb2:?}");
}

/// A `sensitive` path is never cached, in either direction.
#[test]
fn a_sensitive_path_is_never_cached() {
    let _g = serial();
    let f = fixture();
    let sensitive = f.work.to_string_lossy().replace('\\', "/");
    let (n, _peer) = two_nodes(
        &f.root,
        &format!("local_slots = 1\nprefer_remote = true\nsensitive = [\"{sensitive}\"]"),
        "local_slots = 2",
    );

    build_ok(&n, &f.work, &f.target);
    wipe(&f.target);
    build_ok(&n, &f.work, &f.target);
    let c = cache(&n.home);
    assert_eq!(
        (c.local, c.farm, c.stored),
        (0, 0, 0),
        "a sensitive path entered the cache: {c:?}"
    );
    let mut cmd = crabfarm(&n.home);
    cmd.args(["cache", "stats"]);
    let stats = run(cmd, 20);
    assert!(stats.stdout.contains("0 entries"), "{}", stats.stdout);
    // CF-28 R3: not even the output blobs of the remote jobs were kept.
    let left = walkdir_files(&n.home.join("ccache"));
    assert!(
        left.is_empty(),
        "a sensitive job left files in the cache store: {left:?}"
    );
}

/// Control for the test above: the same single node WITHOUT the sensitive
/// prefix does hit, so the sensitive test can only pass because of the prefix.
/// Also: a damaged cache file makes the build run normally, and the build
/// heals the cache.
#[test]
fn a_tampered_cache_file_means_a_normal_run_and_heals() {
    let _g = serial();
    let f = fixture();
    let (n, _peer) = proving_farm(&f);

    build_ok(&n, &f.work, &f.target);
    let first = outputs(&f.target);
    let stored = cache(&n.home).stored;
    assert!(stored >= ELIGIBLE);

    // Damage every file of the cache's store.
    let mut damaged = 0;
    for e in walkdir_files(&n.home.join("ccache").join("blobs")) {
        let mut raw = std::fs::read(&e).expect("read blob");
        let last = raw.len() - 1;
        raw[last] ^= 0xff;
        std::fs::write(&e, raw).expect("damage blob");
        damaged += 1;
    }
    assert!(damaged >= ELIGIBLE, "nothing to damage? {damaged}");

    wipe(&f.target);
    build_ok(&n, &f.work, &f.target);
    let c = cache(&n.home);
    assert_eq!(c.local, 0, "a damaged entry was used: {c:?}");
    assert!(c.unusable >= ELIGIBLE, "{c:?}");
    assert_eq!(
        outputs(&f.target),
        first,
        "a normal run gives the same files"
    );
    assert_eq!(run_app(&f.target), app_text(&f.work));

    // The rebuild stored fresh entries: the cache works again.
    wipe(&f.target);
    build_ok(&n, &f.work, &f.target);
    let c = cache(&n.home);
    assert!(c.local >= ELIGIBLE, "the cache did not heal: {c:?}");
}

fn walkdir_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walkdir_files(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn cache_clear_empties_the_cache_and_stats_reads_it() {
    let _g = serial();
    let f = fixture();
    let (n, _peer) = proving_farm(&f);
    build_ok(&n, &f.work, &f.target);
    let mut c = crabfarm(&n.home);
    c.args(["cache", "stats"]);
    let before = run(c, 20);
    assert!(
        before.ok && !before.stdout.contains("0 entries"),
        "{}",
        before.stdout
    );
    assert!(
        before.stdout.contains("compile cache:"),
        "{}",
        before.stdout
    );
    let mut c = crabfarm(&n.home);
    c.args(["cache", "clear"]);
    assert!(run(c, 20).ok);
    let mut c = crabfarm(&n.home);
    c.args(["cache", "stats"]);
    assert!(run(c, 20).stdout.contains("0 entries"));
    // A clean build after `clear` is a miss everywhere.
    wipe(&f.target);
    build_ok(&n, &f.work, &f.target);
    assert_eq!(cache(&n.home).local, 0);
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

/// A crate that reads a variable the job does not carry (`option_env!`): its
/// result depends on something outside the cache key, so an entry made under
/// one value must never be served under another, in either direction.
#[test]
fn a_variable_the_crate_reads_never_makes_a_stale_hit() {
    let _g = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let work = tmp.path().join("probe");
    write(
        &work.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"probe_lib\", \"probe_app\"]\n",
    );
    write(
        &work.join("probe_lib/Cargo.toml"),
        "[package]\nname = \"probe_lib\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &work.join("probe_lib/src/lib.rs"),
        "pub const PROBE: Option<&str> = option_env!(\"CF_CACHE_PROBE\");\n",
    );
    write(
        &work.join("probe_app/Cargo.toml"),
        "[package]\nname = \"probe_app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nprobe_lib = { path = \"../probe_lib\" }\n",
    );
    write(
        &work.join("probe_app/src/main.rs"),
        "fn main() { println!(\"probe={}\", probe_lib::PROBE.unwrap_or(\"none\")); }\n",
    );
    let target = tmp.path().join("target");
    let n = single_node(tmp.path(), "");
    let exe = target.join("release").join(if cfg!(windows) {
        "probe_app.exe"
    } else {
        "probe_app"
    });
    let build = |value: Option<&str>| -> String {
        let _ = std::fs::remove_dir_all(&target);
        let mut c = crabfarm(&n.home);
        c.args([
            "cargo",
            "build",
            "--release",
            "--color",
            "never",
            "--manifest-path",
        ])
        .arg(work.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_NET_OFFLINE", "true")
        .env("RUSTC_WRAPPER", "")
        .env_remove("CF_CACHE_PROBE");
        if let Some(v) = value {
            c.env("CF_CACHE_PROBE", v);
        }
        let b = run(c, 150);
        assert!(b.ok, "build failed: {}\n{}", b.stderr, node_log(&n.home));
        let o = run(Command::new(&exe), 30);
        assert!(o.ok);
        o.stdout.trim().to_string()
    };
    let entries = |n: &Node| -> bool {
        let mut cmd = crabfarm(&n.home);
        cmd.args(["cache", "stats"]);
        !run(cmd, 20).stdout.starts_with("0 entries")
    };
    assert_eq!(build(None), "probe=none");
    assert!(entries(&n), "the first build stored its result");
    // The entry exists now (compiled without the variable). With it set, the
    // wrapper rejects the hit and compiles here.
    assert_eq!(build(Some("1")), "probe=1");
    // CF-28 R6: the rejected entry is deleted, not just not used.
    assert!(!entries(&n), "a rejected hit left its entry in the cache");
    // That run saw the variable, so it stored nothing: this one is a miss and
    // is kept again.
    assert_eq!(build(None), "probe=none", "a stale entry was served");
    assert!(entries(&n));
    // From here the wrapper knows the crate reads the variable: runs that set
    // it neither use nor change the cache.
    assert_eq!(build(Some("2")), "probe=2");
    assert_eq!(build(Some("1")), "probe=1");
    // No proc macro is in the closure of `probe_lib`, so its local result is
    // kept when the run did not see the variable (the first and the third
    // build), and never when it did.
    let c = cache(&n.home);
    assert_eq!(c.stored, 2, "{c:?}");
}

/// A workspace whose `user` crate calls a proc macro that reads
/// `../outside.txt` while it expands: a file outside the package directory
/// that neither the dep-info nor the cache key knows about.
fn outside_workspace(root: &Path) -> PathBuf {
    let work = root.join("outside");
    write(
        &work.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"mac\", \"user\", \"app\"]\n",
    );
    write(
        &work.join("mac/Cargo.toml"),
        "[package]\nname = \"mac\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\nproc-macro = true\n",
    );
    write(
        &work.join("mac/src/lib.rs"),
        "use proc_macro::TokenStream;\n\
         #[proc_macro]\n\
         pub fn outside(_: TokenStream) -> TokenStream {\n\
         \x20   let dir = std::env::var(\"CARGO_MANIFEST_DIR\").expect(\"manifest dir\");\n\
         \x20   let p = std::path::Path::new(&dir).parent().expect(\"parent\").join(\"outside.txt\");\n\
         \x20   let text = std::fs::read_to_string(p).expect(\"outside.txt\");\n\
         \x20   format!(\"{:?}\", text.trim()).parse().expect(\"literal\")\n\
         }\n",
    );
    write(
        &work.join("user/Cargo.toml"),
        "[package]\nname = \"user\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nmac = { path = \"../mac\" }\n",
    );
    write(
        &work.join("user/src/lib.rs"),
        "pub const OUTSIDE: &str = mac::outside!();\n",
    );
    write(
        &work.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nuser = { path = \"../user\" }\n",
    );
    write(
        &work.join("app/src/main.rs"),
        "fn main() { println!(\"outside={}\", user::OUTSIDE); }\n",
    );
    work
}

/// The optional read succeeds on a peer with a different value. The bridge
/// also exercises a proc macro present only in the transitive dependency closure.
fn optional_outside_workspace(root: &Path) -> PathBuf {
    let work = outside_workspace(root);
    let source = std::fs::read_to_string(work.join("mac/src/lib.rs")).unwrap();
    write(
        &work.join("mac/src/lib.rs"),
        &source.replace(
            "read_to_string(p).expect(\"outside.txt\")",
            "read_to_string(p).unwrap_or_else(|_| \"absent\".into())",
        ),
    );
    write(
        &work.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"mac\", \"user\", \"bridge\", \"app\"]\n",
    );
    write(
        &work.join("bridge/Cargo.toml"),
        "[package]\nname = \"bridge\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nuser = { path = \"../user\" }\n",
    );
    write(&work.join("bridge/src/lib.rs"), "pub use user::OUTSIDE;\n");
    write(
        &work.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nbridge = { path = \"../bridge\" }\n",
    );
    write(
        &work.join("app/src/main.rs"),
        "fn main() { println!(\"outside={}\", bridge::OUTSIDE); }\n",
    );
    work
}

#[test]
fn strict_proc_macro_policy_blocks_optional_reads_without_result_cache() {
    let _g = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let work = optional_outside_workspace(tmp.path());
    let target = tmp.path().join("target");
    let (n, _peer) = two_nodes(
        tmp.path(),
        "local_slots = 1\nprefer_remote = true\ncache = false",
        "local_slots = 2\ncache = false",
    );
    crabfarm_management::settings::set_proc_macro_policy(
        &n.home,
        crabfarm::config::ProcMacroPolicy::Strict,
    )
    .unwrap();
    assert_eq!(
        crabfarm_management::settings::apply_proc_macro_policy(
            &n.home,
            crabfarm::config::ProcMacroPolicy::Strict
        )
        .unwrap(),
        crabfarm_management::settings::ApplyOutcome::Applied
    );
    for text in ["one", "two"] {
        write(&work.join("outside.txt"), text);
        assert_eq!(build_app(&n, &work, &target), format!("outside={text}"));
    }
    assert!(remote_ok(&n.home) > 0, "the macro itself remains eligible");
    let st = status(&n.home);
    assert!(
        st.contains("4 proc-macro dependency jobs kept local"),
        "{st}"
    );
}

#[test]
fn strict_proc_macro_policy_bypasses_existing_local_and_farm_results() {
    let _g = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let work = optional_outside_workspace(tmp.path());
    let target = tmp.path().join("target");
    let (n, _peer) = two_nodes(
        tmp.path(),
        "local_slots = 1\nprefer_remote = true",
        "local_slots = 2",
    );
    // With no optional file, local and remote results agree. Seed entries
    // under the old sandbox policy, then prove that they are usable hits.
    assert_eq!(build_app(&n, &work, &target), "outside=absent");
    assert_eq!(build_app(&n, &work, &target), "outside=absent");
    assert!(
        cache(&n.home).local >= 3,
        "the old entries must be replayable"
    );
    let clear_local = || {
        let mut c = crabfarm(&n.home);
        c.args(["cache", "clear"]);
        assert!(run(c, 20).ok);
    };
    clear_local();
    assert_eq!(build_app(&n, &work, &target), "outside=absent");
    assert!(
        cache(&n.home).farm >= 3,
        "the old entries must be replayable from the farm"
    );
    crabfarm_management::settings::set_proc_macro_policy(
        &n.home,
        crabfarm::config::ProcMacroPolicy::Strict,
    )
    .unwrap();
    assert_eq!(
        crabfarm_management::settings::apply_proc_macro_policy(
            &n.home,
            crabfarm::config::ProcMacroPolicy::Strict
        )
        .unwrap(),
        crabfarm_management::settings::ApplyOutcome::Applied
    );
    for (text, clear_local) in [("one", false), ("two", false), ("three", true)] {
        if clear_local {
            let mut c = crabfarm(&n.home);
            c.args(["cache", "clear"]);
            assert!(run(c, 20).ok);
        }
        write(&work.join("outside.txt"), text);
        assert_eq!(build_app(&n, &work, &target), format!("outside={text}"));
    }
    assert!(cache(&n.home).farm > 0, "the farm cache was exercised");
    let st = status(&n.home);
    assert!(
        st.contains("6 proc-macro dependency jobs kept local"),
        "{st}"
    );
}

/// A proc macro reads a file outside the package directory. A local result of
/// a crate with a proc macro in its closure is never kept, so it must never be
/// served from the cache:
/// after the file changes, the next build (from a clean target) shows it.
#[test]
fn a_crate_that_reads_a_file_outside_its_package_is_never_served_stale() {
    let _g = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let work = outside_workspace(tmp.path());
    let target = tmp.path().join("target");
    let n = single_node(tmp.path(), "");
    let exe = target
        .join("release")
        .join(if cfg!(windows) { "app.exe" } else { "app" });
    let build = |text: &str| -> String {
        write(&work.join("outside.txt"), text);
        let _ = std::fs::remove_dir_all(&target);
        let b = cargo_build(&n.home, &work, &target);
        assert!(b.ok, "build failed: {}\n{}", b.stderr, node_log(&n.home));
        let o = run(Command::new(&exe), 30);
        assert!(o.ok);
        o.stdout.trim().to_string()
    };
    assert_eq!(build("one"), "outside=one");
    assert_eq!(build("two"), "outside=two", "a stale result was served");
    assert_eq!(build("three"), "outside=three", "a stale result was served");
    let c = cache(&n.home);
    // `mac` has no proc macro in its closure, so its result is kept; `user`
    // runs the macro and, built locally, is never kept.
    // (cargo runs rustc for `mac` twice, so `stored` counts it twice.)
    assert_eq!(c.farm, 0, "{c:?}");
    assert!(
        c.stored >= 1 && c.local >= 2,
        "mac is kept and served: {c:?}"
    );
    assert!(
        not_cached(&n.home) >= 3,
        "user ran three times and was never kept: {c:?}"
    );
}

/// A crate without a proc macro in its closure is cached when it builds
/// locally (the node restarted without `prefer_remote`, so the free local slots
/// take the job); `core_lib`, which runs the proc macro of `derive_mac`, is
/// rebuilt every time: only a remote result of such a crate is kept.
#[test]
fn only_crates_without_a_proc_macro_are_cached_when_they_build_locally() {
    let _g = serial();
    let f = fixture();
    let (mut n1, mut n2) = proving_farm(&f);
    build_ok(&n1, &f.work, &f.target);
    assert!(
        remote_ok(&n1.home) >= REMOTE_PROVEN,
        "the first build uses the peer"
    );

    // No peer from now on: every job runs here.
    stop(&mut n2);
    restart(&mut n1, n2.port, "local_slots = 4", false);

    // A changed `util` gives it and `core_lib` (which depends on it) new keys.
    let util = f.work.join("util").join("src").join("lib.rs");
    let mut text = std::fs::read_to_string(&util).expect("read lib.rs");
    text.push_str("\npub fn added_for_the_test() {}\n");
    std::fs::write(&util, text).expect("write lib.rs");

    wipe(&f.target);
    build_ok(&n1, &f.work, &f.target);
    assert_eq!(remote_ok(&n1.home), 0, "nothing went to the peer");
    let c = cache(&n1.home);
    assert!(c.stored >= 1, "util was not stored: {c:?}");
    let skipped = not_cached(&n1.home);
    assert!(skipped >= 1, "core_lib ran locally with a macro: {skipped}");

    wipe(&f.target);
    build_ok(&n1, &f.work, &f.target);
    let c2 = cache(&n1.home);
    assert!(
        c2.local >= c.local + ELIGIBLE - 1,
        "derive_mac, util and embed are local hits now: {c:?} then {c2:?}"
    );
    assert!(
        c2.misses > c.misses,
        "core_lib is not cached and misses again: {c:?} then {c2:?}"
    );
    assert!(not_cached(&n1.home) > skipped, "core_lib was skipped again");
    assert_eq!(run_app(&f.target), app_text(&f.work));
}

/// The same crate on a farm: it fails on the peer (the file is not in the
/// sandbox), builds locally, shows the changed file every time and is never
/// cached (a local result of a crate with a proc macro is not kept, and a
/// failed remote run is not kept either).
#[test]
fn a_crate_that_fails_on_a_peer_and_builds_locally_is_not_cached() {
    let _g = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let work = outside_workspace(tmp.path());
    let target = tmp.path().join("target");
    let (n, _peer) = two_nodes(
        tmp.path(),
        "local_slots = 1\nprefer_remote = true",
        "local_slots = 2",
    );
    let exe = target
        .join("release")
        .join(if cfg!(windows) { "app.exe" } else { "app" });
    for text in ["one", "two", "three"] {
        write(&work.join("outside.txt"), text);
        let _ = std::fs::remove_dir_all(&target);
        let b = cargo_build(&n.home, &work, &target);
        assert!(b.ok, "build failed: {}\n{}", b.stderr, node_log(&n.home));
        let o = run(Command::new(&exe), 30);
        assert!(o.ok);
        assert_eq!(
            o.stdout.trim(),
            format!("outside={text}"),
            "a stale result was served\n{}",
            node_log(&n.home)
        );
    }
    assert!(
        not_cached(&n.home) >= 3,
        "user ran locally three times and was never cached"
    );
}

/// CF-30 P3: a node that keeps nothing (`retain_blobs = false`) does not serve
/// entries either, even ones an earlier run of it stored.
#[test]
fn a_node_that_retains_nothing_serves_nothing_to_the_farm() {
    let _g = serial();
    let f = fixture();
    let (mut a, b) = proving_farm(&f);
    build_ok(&a, &f.work, &f.target);
    assert!(cache(&a.home).stored >= ELIGIBLE);
    let mut c = crabfarm(&b.home);
    c.args(["cache", "clear"]);
    assert!(run(c, 20).ok);

    restart(
        &mut a,
        b.port,
        "local_slots = 1\nprefer_remote = true\nretain_blobs = false",
        true,
    );
    wipe(&f.target);
    build_ok(&b, &f.work, &f.target);
    let cb = cache(&b.home);
    assert_eq!(
        cb.farm, 0,
        "B was served by a node that keeps nothing: {cb:?}"
    );
    assert_eq!(run_app(&f.target), app_text(&f.work));
}

// ------------------------------------------------------------ CF-28 helpers

/// `mac` (proc macro), `user` (calls it) and `app` (prints the result).
fn macro_workspace(root: &Path, mac_src: &str, user_src: &str) -> PathBuf {
    let work = outside_workspace(root);
    write(&work.join("mac/src/lib.rs"), mac_src);
    write(&work.join("user/src/lib.rs"), user_src);
    work
}

/// Stop a node's process (its data stays).
fn stop(n: &mut Node) {
    drop(n._proc.take());
}

/// Restart `n` with new config lines; with `wait_peer`, wait until it sees its
/// peer again. Without it the peer is expected to be stopped: every job then
/// runs here (`NoPeer`), which is what the tests that need a local build ask
/// for (a free local slot alone does not always keep a job off the peer).
fn restart(n: &mut Node, peer_port: u16, extra: &str, wait_peer: bool) {
    drop(n._proc.take());
    let _ = std::fs::remove_file(n.home.join("ipc.port"));
    write_config(&n.home, "node-one", n.port, peer_port, extra);
    n._proc = Some(start_node(&n.home));
    if !wait_peer {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(90);
    while !status(&n.home).contains("1 of 1 peers online") {
        assert!(
            Instant::now() < deadline,
            "peer never reconnected\nlog:\n{}",
            node_log(&n.home)
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Build the macro workspace from a clean target and return what `app` prints.
fn build_app(n: &Node, work: &Path, target: &Path) -> String {
    let _ = std::fs::remove_dir_all(target);
    let b = cargo_build(&n.home, work, target);
    assert!(b.ok, "build failed: {}\n{}", b.stderr, node_log(&n.home));
    let exe = target
        .join("release")
        .join(if cfg!(windows) { "app.exe" } else { "app" });
    let o = run(Command::new(exe), 30);
    assert!(o.ok, "the app failed to run");
    o.stdout.trim().to_string()
}

// ------------------------------------------------------------ CF-28 R1

/// One proc-macro crate, two macros: `a!` is a constant, `b!` reads
/// `../outside.txt` while it expands (a file neither the dep-info nor the cache
/// key knows about).
const MAC_TWO: &str = "use proc_macro::TokenStream;\n\
     #[proc_macro]\n\
     pub fn a(_: TokenStream) -> TokenStream {\n\
     \x20   \"\\\"v1\\\"\".parse().expect(\"literal\")\n\
     }\n\
     #[proc_macro]\n\
     pub fn b(_: TokenStream) -> TokenStream {\n\
     \x20   let dir = std::env::var(\"CARGO_MANIFEST_DIR\").expect(\"manifest dir\");\n\
     \x20   let p = std::path::Path::new(&dir).parent().expect(\"parent\").join(\"outside.txt\");\n\
     \x20   let text = std::fs::read_to_string(p).expect(\"outside.txt\");\n\
     \x20   format!(\"{:?}\", text.trim()).parse().expect(\"literal\")\n\
     }\n";

/// R1 (review of c4f5125). The proc-macro crate is NOT edited: `user` first
/// uses the constant `a!` (built on the peer), then switches to `b!`, which
/// reads a file outside the package, and builds locally because the peer is
/// gone. Whatever a local run of a crate with a proc macro in its closure
/// produced may depend on files the key does not cover, so it must not be
/// stored: every build after the outside file changed shows the new text.
#[test]
fn a_crate_that_switches_macros_is_never_served_stale() {
    let _g = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let work = macro_workspace(
        tmp.path(),
        MAC_TWO,
        "pub const OUTSIDE: &str = mac::a!();\n",
    );
    let target = tmp.path().join("target");
    let (mut n, mut peer) = two_nodes(
        tmp.path(),
        "local_slots = 1\nprefer_remote = true",
        "local_slots = 2",
    );
    assert_eq!(build_app(&n, &work, &target), "outside=v1");
    assert!(remote_ok(&n.home) >= 2, "mac and user ran on the peer");

    stop(&mut peer);
    restart(&mut n, peer.port, "local_slots = 4", false);
    write(
        &work.join("user/src/lib.rs"),
        "pub const OUTSIDE: &str = mac::b!();\n",
    );
    for text in ["one", "two", "three"] {
        write(&work.join("outside.txt"), text);
        assert_eq!(
            build_app(&n, &work, &target),
            format!("outside={text}"),
            "a stale result was served\n{}",
            node_log(&n.home)
        );
    }
    let st = status(&n.home);
    assert!(st.contains("0 remote failed"), "{st}");
    assert!(
        not_cached(&n.home) >= 3,
        "user ran locally three times and was never kept"
    );
}

// ------------------------------------------------------------ CF-28 IPC version

/// One IPC connection to the node of `home`: send `frames` (raw bodies), then
/// read the decoded answers until the node closes or `want` of them arrived.
fn ipc_exchange(home: &Path, frames: &[&[u8]], want: usize) -> Vec<crabfarm::proto::Message> {
    use std::io::{Read, Write};
    let port: u16 = std::fs::read_to_string(home.join("ipc.port"))
        .expect("ipc.port")
        .trim()
        .parse()
        .expect("port");
    let mut tcp = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    for body in frames {
        let mut frame = (body.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(body);
        tcp.write_all(&frame).expect("send");
    }
    let mut got = Vec::new();
    while got.len() < want {
        let mut hdr = [0u8; 4];
        if tcp.read_exact(&mut hdr).is_err() {
            break;
        }
        let mut b = vec![0u8; u32::from_le_bytes(hdr) as usize];
        tcp.read_exact(&mut b).expect("frame body");
        got.push(postcard::from_bytes(&b).expect("decode"));
    }
    got
}

/// A wrapper of another protocol version (the frame of protocol 5 without a
/// version, or one that says 5) is refused with a clear error and the
/// connection closed: the node neither hangs nor misreads what follows. A
/// wrong token learns nothing, not even the version.
#[test]
fn a_wrapper_of_another_protocol_version_is_refused_with_an_error() {
    use crabfarm::proto::{Message, PROTO_VERSION};
    let _g = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let n = single_node(tmp.path(), "");
    let token: [u8; 32] = std::fs::read(n.home.join("ipc.token"))
        .expect("token")
        .try_into()
        .expect("32 bytes");
    let enc = |token: [u8; 32], proto: u16| {
        postcard::to_stdvec(&Message::IpcAuth { token, proto }).unwrap()
    };
    let query = postcard::to_stdvec(&Message::QueryStatus).unwrap();

    let mut old = enc(token, 0);
    old.pop(); // protocol 5 sent the token alone
    for (what, frame) in [
        ("no version", old),
        ("version 5", enc(token, PROTO_VERSION - 1)),
    ] {
        let got = ipc_exchange(&n.home, &[&frame, &query], 2);
        assert!(
            matches!(&got[..], [Message::Error { message }] if message.contains("update crabfarm")),
            "{what}: {got:?}"
        );
    }
    // The same token with this node's version is served.
    let got = ipc_exchange(&n.home, &[&enc(token, PROTO_VERSION), &query], 1);
    assert!(
        matches!(&got[..], [Message::FarmStatus { .. }]),
        "a matching wrapper is answered: {got:?}"
    );
    // A wrong token learns nothing.
    let mut bad = token;
    bad[0] ^= 1;
    let got = ipc_exchange(&n.home, &[&enc(bad, PROTO_VERSION - 1)], 1);
    assert!(got.is_empty(), "{got:?}");
}

/// Same registry source, separate worktrees/outputs: shared results must match
/// an independent local compile under the same declared stable path policy.
#[test]
#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn stable_registry_results_cross_worktrees_and_restore_current_paths() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = two_nodes(
        tmp.path(),
        "local_slots = 1\nprefer_remote = true",
        "local_slots = 1",
    );
    let source = tmp.path().join("registry/src/test/probe");
    std::fs::create_dir_all(source.join("src")).unwrap();
    std::fs::write(source.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\npub fn source() -> &'static str { file!() }\nfn deliberately_unused() {}\n").unwrap();
    let rustc = crabfarm::toolchain::query(Path::new("rustc")).unwrap();
    let mut locations = Vec::new();
    for name in ["a", "b", "independent"] {
        let cwd = tmp.path().join(name);
        let out = tmp.path().join(format!("out-{name}"));
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        locations.push((cwd, out));
    }
    let compile = |home: &Path, index: usize, source: &Path| {
        let (cwd, out) = &locations[index];
        let mut command = crabfarm(home);
        command
            .arg("rustc")
            .args([
                "--crate-name",
                "probe",
                "--crate-type=rlib",
                "--edition=2024",
                "--emit=dep-info,metadata,link",
                "--error-format=json",
                "--json=artifacts",
                "-C",
                "extra-filename=-shared",
                "-C",
                "debuginfo=2",
                "--target",
                &rustc.host,
            ])
            .arg(source.join("src/lib.rs"))
            .arg("--out-dir")
            .arg(out)
            .current_dir(cwd)
            .env("CARGO_MANIFEST_DIR", source)
            .env("CARGO_MANIFEST_PATH", source.join("Cargo.toml"))
            .env("CARGO_RUSTC_CURRENT_DIR", cwd)
            .env_remove("OUT_DIR")
            .env_remove("CARGO_PRIMARY_PACKAGE")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "");
        let result = run(command, 45);
        assert!(result.ok, "{}\n{}", result.stderr, node_log(home));
        result
    };
    compile(&a.home, 0, &source);
    assert_eq!(
        remote_ok(&a.home),
        1,
        "must execute the first compile remotely: {}\n{}",
        status(&a.home),
        node_log(&b.home)
    );
    let before = cache(&a.home);
    assert_eq!(before.stored, 1, "{}", node_log(&a.home));
    let replay = compile(&a.home, 1, &source);
    assert_eq!(
        cache(&a.home).local,
        before.local + 1,
        "{}",
        status(&a.home)
    );
    assert!(replay.stderr.contains("deliberately_unused"));
    assert!(
        !replay
            .stderr
            .contains(&locations[0].1.to_string_lossy().replace('\\', "\\\\"))
    );
    let dep = std::fs::read_to_string(locations[1].1.join("probe-shared.d")).unwrap();
    assert!(!dep.contains(&locations[0].1.to_string_lossy().to_string()));
    assert!(
        dep.contains(&locations[1].1.to_string_lossy().to_string()),
        "{dep}"
    );
    // No farm identity or daemon: exercise the wrapper's node-absent policy.
    let offline = tmp.path().join("offline");
    std::fs::create_dir_all(&offline).unwrap();
    compile(&offline, 2, &source);
    for suffix in ["rlib", "rmeta"] {
        let name = format!("libprobe-shared.{suffix}");
        let remote = std::fs::read(locations[0].1.join(&name)).unwrap();
        let local = std::fs::read(locations[2].1.join(&name)).unwrap();
        assert_eq!(
            blake3::hash(&remote),
            blake3::hash(&local),
            "independent local artifact differs: {name}; first difference {:?}",
            remote.iter().zip(&local).position(|(a, b)| a != b)
        );
        assert_eq!(
            std::fs::read(locations[0].1.join(&name)).unwrap(),
            std::fs::read(locations[1].1.join(&name)).unwrap(),
            "replayed artifact differs: {name}"
        );
    }
    let app = tmp.path().join("app.rs");
    std::fs::write(&app, "fn main() { assert_eq!(probe::answer(), 42); assert!(probe::source().contains(\"registry\")); }").unwrap();
    let exe = tmp
        .path()
        .join(if cfg!(windows) { "app.exe" } else { "app" });
    let mut link = Command::new("rustc");
    link.arg(&app)
        .arg("--edition=2024")
        .arg("--extern")
        .arg(format!(
            "probe={}",
            locations[1].1.join("libprobe-shared.rlib").display()
        ))
        .arg("-o")
        .arg(&exe);
    assert!(run(link, 45).ok, "shared library must link");
    assert!(
        run(Command::new(&exe), 15).ok,
        "shared library must execute correctly"
    );
    let mut clear = crabfarm(&a.home);
    clear.args(["cache", "clear"]);
    assert!(run(clear, 20).ok);
    let farm_before = cache(&a.home).farm;
    for entry in std::fs::read_dir(&locations[1].1).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    compile(&a.home, 1, &source);
    assert_eq!(
        cache(&a.home).farm,
        farm_before + 1,
        "shared farm fetch must relocate producer paths: {}",
        status(&a.home)
    );
    for entry in std::fs::read_dir(&locations[1].1).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    compile(&a.home, 1, &source);
    assert_eq!(cache(&a.home).local, before.local + 2);
    assert!(locations[1].1.join("libprobe-shared.rlib").is_file());
    let remote_before = remote_ok(&a.home);
    std::fs::write(
        source.join("src/lib.rs"),
        "pub fn answer() -> u32 { 43 }\npub fn source() -> &'static str { file!() }\n",
    )
    .unwrap();
    compile(&a.home, 1, &source);
    assert_eq!(
        remote_ok(&a.home),
        remote_before + 1,
        "changed input must miss both caches"
    );

    // Bounded Batch 5 probe: byte-identical sources in a different registry
    // home must NOT hit the earlier shared entry. file!() and debug/source
    // metadata still expose this physical location; it is not a declared role.
    let moved = tmp.path().join("other-home/registry/src/test/probe");
    copy_dir(&source, &moved);
    let before = cache(&a.home);
    let remote_before = remote_ok(&a.home);
    compile(&a.home, 1, &moved);
    let after = cache(&a.home);
    assert_eq!(
        after.local, before.local,
        "registry-home change hit local cache"
    );
    assert_eq!(
        after.farm, before.farm,
        "registry-home change hit farm cache"
    );
    assert_eq!(
        remote_ok(&a.home),
        remote_before + 1,
        "registry-home change must compile"
    );
    compile(&offline, 2, &moved);
    for suffix in ["rlib", "rmeta"] {
        let name = format!("libprobe-shared.{suffix}");
        assert_eq!(
            std::fs::read(locations[1].1.join(&name)).unwrap(),
            std::fs::read(locations[2].1.join(&name)).unwrap(),
            "moved-registry remote artifact must match independent local: {name}"
        );
    }
}

#[test]
fn retained_inputs_are_counted_without_compile_cache_and_failed_compiles_still_count() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let (a, _b) = two_nodes(
        tmp.path(),
        "local_slots = 1\nprefer_remote = true\ncache = false",
        "local_slots = 1\ncache = false",
    );
    let work = tmp.path().join("work");
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let lib = work.join("lib.rs");
    std::fs::write(&lib, "pub fn answer() -> u32 { 42 }").unwrap();
    let compile = || {
        let mut command = crabfarm(&a.home);
        command
            .arg("rustc")
            .arg(&lib)
            .args([
                "--crate-name",
                "retention_probe",
                "--crate-type=rlib",
                "--emit=dep-info,metadata,link",
                "-C",
                "extra-filename=-probe",
                "--out-dir",
            ])
            .arg(&out)
            .current_dir(&work)
            .env("CARGO_MANIFEST_DIR", &work)
            .env_remove("OUT_DIR")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "");
        run(command, 45)
    };
    assert!(compile().ok);
    assert!(status(&a.home).contains("across 0 of 1 remote compilation attempts"));
    assert!(compile().ok);
    let warm = status(&a.home);
    assert!(
        warm.contains("(1 blobs) across 1 of 2 remote compilation attempts"),
        "{warm}"
    );
    std::fs::write(&lib, "compile_error!(\"expected\");").unwrap();
    assert!(!compile().ok);
    assert!(!compile().ok);
    let failed = status(&a.home);
    assert!(
        failed.contains("(2 blobs) across 2 of 4 remote compilation attempts"),
        "{failed}"
    );
}

#[test]
#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn shared_registry_dependency_leaves_cargo_fresh_in_separate_worktrees() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let (node, _peer) = two_nodes(
        tmp.path(),
        "local_slots = 1\nprefer_remote = true",
        "local_slots = 1",
    );
    let dependency = tmp.path().join("registry/src/test/shared_dep");
    std::fs::create_dir_all(dependency.join("src")).unwrap();
    std::fs::write(
        dependency.join("Cargo.toml"),
        "[package]\nname = 'shared_dep'\nversion = '0.1.0'\nedition = '2024'\n",
    )
    .unwrap();
    std::fs::write(
        dependency.join("src/lib.rs"),
        "pub fn answer() -> u32 { 42 }\n",
    )
    .unwrap();
    let middle = tmp.path().join("registry/src/test/shared_middle");
    std::fs::create_dir_all(middle.join("src")).unwrap();
    std::fs::write(middle.join("Cargo.toml"), "[package]\nname = 'shared_middle'\nversion = '0.1.0'\nedition = '2024'\n[dependencies]\nshared_dep = { path = '../shared_dep' }\n").unwrap();
    std::fs::write(
        middle.join("src/lib.rs"),
        "pub fn answer() -> u32 { shared_dep::answer() }\n",
    )
    .unwrap();
    let top = tmp.path().join("registry/src/test/shared_top");
    std::fs::create_dir_all(top.join("src")).unwrap();
    std::fs::write(top.join("Cargo.toml"), "[package]\nname = 'shared_top'\nversion = '0.1.0'\nedition = '2024'\n[dependencies]\nshared_middle = { path = '../shared_middle' }\n").unwrap();
    std::fs::write(
        top.join("src/lib.rs"),
        "pub fn answer() -> u32 { shared_middle::answer() }\n",
    )
    .unwrap();
    let offline = tmp.path().join("offline");
    std::fs::create_dir_all(&offline).unwrap();
    let mut artifacts = None;
    for name in ["worktree-a", "worktree-b", "worktree-local"] {
        let work = tmp.path().join(name);
        let target = tmp.path().join(format!("target-{name}"));
        std::fs::create_dir_all(work.join("src")).unwrap();
        std::fs::write(work.join("Cargo.toml"), "[package]\nname = 'app'\nversion = '0.1.0'\nedition = '2024'\n[dependencies]\nshared_top = { path = '../registry/src/test/shared_top' }\n").unwrap();
        std::fs::write(
            work.join("src/main.rs"),
            "fn main() { println!(\"{}\", shared_top::answer()); }\n",
        )
        .unwrap();
        let home = if name == "worktree-local" {
            &offline
        } else {
            &node.home
        };
        let mut command = cargo_build_command(home, &work, &target);
        command.current_dir(&work);
        let result = run(command, 90);
        assert!(result.ok, "{}\n{}", result.stderr, node_log(&node.home));
        assert_eq!(run_app(&target).trim(), "42");
        let hashes: BTreeMap<_, _> = outputs(&target)
            .into_iter()
            .filter(|(path, _)| path.ends_with(".rmeta") || path.ends_with(".rlib"))
            .collect();
        if let Some(first) = &artifacts {
            assert_eq!(
                &hashes, first,
                "independent/replayed dependency artifacts must be byte-identical: {name}"
            );
        } else {
            artifacts = Some(hashes);
        }

        let mut fresh = cargo_build_command(home, &work, &target);
        fresh.current_dir(&work);
        let result = run(fresh, 60);
        assert!(
            result.ok && !result.stderr.contains("Compiling"),
            "Cargo dep-info must remain fresh: {}",
            result.stderr
        );
    }
    assert_eq!(
        remote_ok(&node.home),
        3,
        "second worktree should use the shared entry: {}",
        status(&node.home)
    );
    assert_eq!(cache(&node.home).local, 3, "{}", status(&node.home));
    assert!(
        status(&node.home).contains("of 3 remote compilation attempts"),
        "cache replay must not count as another input reuse attempt"
    );
}

#[test]
fn debug_library_delegates_with_a_pipelined_incremental_dependency() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("debug-workspace");
    let target = tmp.path().join("debug-target");
    let cargo_home = tmp.path().join("cargo-home");
    std::fs::create_dir(&cargo_home).unwrap();
    write(
        &work.join("rust-toolchain.toml"),
        include_str!("../rust-toolchain.toml"),
    );
    write(
        &work.join("Cargo.toml"),
        r#"
[workspace]
members = ["producer", "consumer", "app"]
resolver = "3"
[profile.dev]
incremental = false
[profile.dev.package.producer]
incremental = true
"#,
    );
    for (name, deps, file, source) in [
        ("producer", "", "lib.rs", "pub fn base() -> u32 { 40 }"),
        (
            "consumer",
            "producer = { path = \"../producer\" }",
            "lib.rs",
            "pub fn value() -> u32 { producer::base() + 2 }",
        ),
        (
            "app",
            "consumer = { path = \"../consumer\" }",
            "main.rs",
            "fn main() { println!(\"{}\", consumer::value()); }",
        ),
    ] {
        write(
            &work.join(name).join("Cargo.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\n{deps}\n"
            ),
        );
        write(&work.join(name).join("src").join(file), source);
    }
    let (node, _peer) = two_nodes(
        tmp.path(),
        "cache = false\ncache_worktrees = false\nlocal_slots = 1\nprefer_remote = true",
        "cache = false\ncache_worktrees = false",
    );
    let build = || {
        let mut cmd = crabfarm(&node.home);
        cmd.current_dir(&work)
            .args(["cargo", "build", "-p", "app", "--color", "never", "-j", "2"])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_NET_OFFLINE", "true")
            // Keep outer build settings from overriding the fixture profiles.
            .env("CARGO_HOME", &cargo_home)
            // Cargo disables incremental compilation under CI, even for this
            // explicitly incremental producer. Exercise the fixture profile.
            .env_remove("CI")
            .env_remove("CARGO_INCREMENTAL")
            .env_remove("CARGO_BUILD_INCREMENTAL")
            .env_remove("CARGO_PROFILE_DEV_INCREMENTAL")
            .env_remove("CRABFARM_BUILD_REPORT")
            .env("RUSTC_WRAPPER", "")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "");
        let built = run(cmd, 120);
        assert!(built.ok, "{}\n{}", built.stderr, node_log(&node.home));
        built.stderr
    };
    let app = target
        .join("debug")
        .join(format!("app{}", std::env::consts::EXE_SUFFIX));
    let output = || {
        let result = run(Command::new(&app), 15);
        assert!(result.ok);
        result.stdout.trim().to_string()
    };
    let first = build();
    assert_eq!(
        remote_ok(&node.home),
        1,
        "{first}\n{}",
        node_log(&node.home)
    );
    assert!(first.contains("Incremental 1"), "{first}");
    assert_eq!(output(), "42");

    let fresh = build();
    assert!(!fresh.contains("Compiling"), "{fresh}");
    assert_eq!(remote_ok(&node.home), 1, "{fresh}");

    let producer = work.join("producer/src/lib.rs");
    write(&producer, "pub fn base() -> u32 { 400 }\n");
    let changed = build();
    assert_eq!(
        remote_ok(&node.home),
        2,
        "{changed}\n{}",
        node_log(&node.home)
    );
    assert_eq!(output(), "402");
    let consumer = work.join("consumer/src/lib.rs");
    write(
        &consumer,
        "pub fn value() -> u32 { producer::base() + 3 }\n",
    );
    let consumer_only = build();
    assert!(
        !consumer_only.contains("Compiling producer"),
        "{consumer_only}"
    );
    assert_eq!(
        remote_ok(&node.home),
        3,
        "{consumer_only}\n{}",
        node_log(&node.home)
    );
    assert_eq!(output(), "403");
}

#[test]
fn declared_generated_file_is_delegated_and_invalidates_exact_results() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let canonical = tmp.path().canonicalize().unwrap();
    let root = crabfarm::proto::ClientPath::from_local(&canonical, tmp.path())
        .unwrap()
        .to_local();
    let work = root.join("work");
    let generated = work.join("generated/data.txt");
    let required = work.join("generated/required.txt");
    let package = work.join("reader");
    let target = root.join("target");
    write(
        &package.join("Cargo.toml"),
        "[package]\nname = 'reader'\nversion = '0.1.0'\nedition = '2024'\n",
    );
    write(
        &package.join("src/lib.rs"),
        "pub fn data() -> &'static str { include_str!(\"../../generated/data.txt\") }\n",
    );
    write(
        &package.join("src/main.rs"),
        "fn main() { println!(\"{}\", reader::data()); }\n",
    );
    write(&generated, "first");
    write(&required, "declared even if unused in this invocation");
    let paths = format!(
        "[[extra_inputs]]\npackage = {:?}\nfiles = [{:?}, {:?}]",
        package.to_string_lossy().replace('\\', "/"),
        generated.to_string_lossy().replace('\\', "/"),
        required.to_string_lossy().replace('\\', "/")
    );
    let (mut node, peer) = two_nodes(
        &root,
        &format!("prefer_remote = true\ncache_worktrees = false\n{paths}"),
        "cache = false",
    );
    let build = |node: &Node, expected: &str| {
        let mut cmd = cargo_build_command(&node.home, &package, &target);
        cmd.current_dir(&package)
            .env_remove("CRABFARM_BUILD_REPORT");
        let out = run(cmd, 90);
        assert!(out.ok, "{}\n{}", out.stderr, node_log(&node.home));
        let app = target
            .join("release")
            .join(format!("reader{}", std::env::consts::EXE_SUFFIX));
        let result = run(Command::new(app), 15);
        assert!(result.ok, "{}", result.stderr);
        assert_eq!(result.stdout.trim(), expected);
        out.stderr
    };
    let first = build(&node, "first");
    assert_eq!(
        remote_ok(&node.home),
        1,
        "{first}\n{}",
        node_log(&node.home)
    );
    write(&generated, "other");
    wipe(&target);
    let second = build(&node, "other");
    assert_eq!(
        remote_ok(&node.home),
        2,
        "{second}\n{}",
        node_log(&node.home)
    );
    wipe(&target);
    let third = build(&node, "other");
    assert_eq!(remote_ok(&node.home), 2, "{third}");
    assert!(third.contains("1 cache hits (1 local, 0 farm)"), "{third}");
    std::fs::remove_file(&required).unwrap();
    wipe(&target);
    let missing = build(&node, "other");
    assert_eq!(remote_ok(&node.home), 2, "{missing}");
    assert!(missing.contains("NotEligible 1"), "{missing}");
    assert!(missing.contains("0 cache hits"), "{missing}");

    // A declared file cannot override local-only policy even if a result for
    // the same inputs already exists from before that policy was configured.
    write(&required, "declared even if unused in this invocation");
    let protected = generated.to_string_lossy().replace('\\', "/");
    restart(
        &mut node,
        peer.port,
        &format!(
            "prefer_remote = true\ncache_worktrees = false\nlocal_only = [{protected:?}]\n{paths}"
        ),
        true,
    );
    wipe(&target);
    let refused = build(&node, "other");
    assert_eq!(remote_ok(&node.home), 0, "{refused}");
    assert!(refused.contains("LocalOnlyPath 1"), "{refused}");
    assert!(refused.contains("0 cache hits"), "{refused}");
}

#[test]
fn cargo_check_delegates_binary_and_test_metadata_and_keeps_cargo_fresh() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("check-workspace");
    let target = tmp.path().join("target");
    write(
        &work.join("Cargo.toml"),
        "[package]\nname = 'metadata_fixture'\nversion = '0.1.0'\nedition = '2024'\n[profile.dev]\nincremental = false\n[profile.test]\nincremental = false\n",
    );
    write(
        &work.join("src/lib.rs"),
        "pub fn value() -> u32 { 42 }\n#[test] fn library_test() { assert_eq!(value(), 42); }\n",
    );
    write(
        &work.join("src/main.rs"),
        "#[deprecated(note = \"metadata binary warning\")] fn old() {}\nfn main() { old(); assert_eq!(metadata_fixture::value(), 42); }\n#[test] fn binary_test() { main(); }\n",
    );
    write(
        &work.join("tests/integration.rs"),
        "#[test] fn integration_test() { assert_eq!(metadata_fixture::value(), 42); }\n",
    );
    // Independent local Cargo run, with identical source/target paths. It has
    // no node and cannot consume a crabfarm result from the remote build.
    let local_home = tmp.path().join("local-baseline");
    write(&local_home.join("config.toml"), "cache_worktrees = false\n");
    for tests in [false, true] {
        let mut local = crabfarm(&local_home);
        local
            .current_dir(&work)
            .args(["cargo", "check", "--color", "never", "-j", "2"])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_NET_OFFLINE", "true")
            .env("RUSTC_WRAPPER", "")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "");
        if tests {
            local.arg("--tests");
        }
        let baseline = run(local, 120);
        assert!(baseline.ok, "{}", baseline.stderr);
        assert!(
            baseline.stderr.contains("metadata binary warning"),
            "{}",
            baseline.stderr
        );
    }
    let metadata_files = || {
        fn walk(root: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>, base: &Path) {
            for entry in std::fs::read_dir(root).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    walk(&path, files, base);
                } else if path.extension().is_some_and(|ext| ext == "rmeta") {
                    let contents = std::fs::read(&path).unwrap();
                    if contents.is_empty() {
                        files.insert(path.strip_prefix(base).unwrap().to_path_buf(), contents);
                    }
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(&target, &mut files, &target);
        files
    };
    let local_metadata = metadata_files();
    assert!(local_metadata.len() >= 3, "binary/test metadata expected");
    wipe(&target);
    let (node, _peer) = two_nodes(
        tmp.path(),
        "prefer_remote = true\ncache_worktrees = false",
        "cache = false",
    );
    let check = |tests: bool| {
        let mut cmd = crabfarm(&node.home);
        cmd.current_dir(&work)
            .args(["cargo", "check", "--color", "never", "-j", "2"])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_NET_OFFLINE", "true")
            .env("RUSTC_WRAPPER", "")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "")
            .env_remove("CRABFARM_BUILD_REPORT");
        if tests {
            cmd.arg("--tests");
        }
        let out = run(cmd, 120);
        assert!(out.ok, "{}\n{}", out.stderr, node_log(&node.home));
        out.stderr
    };
    let first = check(false);
    assert_eq!(
        remote_ok(&node.home),
        2,
        "{first}\n{}",
        node_log(&node.home)
    );
    assert!(first.contains("metadata binary warning"), "{first}");
    let fresh = check(false);
    assert_eq!(remote_ok(&node.home), 2, "{fresh}");
    assert!(!fresh.contains("Checking metadata_fixture"), "{fresh}");
    let tests = check(true);
    let completed = remote_ok(&node.home);
    assert!(
        completed >= 5,
        "three test harnesses must delegate: {tests}\n{}",
        node_log(&node.home)
    );
    assert_eq!(
        metadata_files(),
        local_metadata,
        "binary/test metadata matches the independent local compiler"
    );
    let fresh_tests = check(true);
    assert_eq!(remote_ok(&node.home), completed, "{fresh_tests}");
    assert!(
        !fresh_tests.contains("Checking metadata_fixture"),
        "{fresh_tests}"
    );
    wipe(&target);
    let replay = check(true);
    assert_eq!(remote_ok(&node.home), completed, "{replay}");
    assert!(cache(&node.home).local >= 4, "{replay}");
    assert!(replay.contains("metadata binary warning"), "{replay}");
}

#[test]
fn metadata_checks_keep_proc_macro_policy_and_environment_fallbacks() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("metadata-policy");
    let target = tmp.path().join("target");
    write(
        &work.join("Cargo.toml"),
        "[workspace]\nmembers = ['mac', 'app']\nresolver = '3'\n[profile.dev]\nincremental = false\n",
    );
    write(
        &work.join("mac/Cargo.toml"),
        "[package]\nname = 'mac'\nversion = '0.1.0'\nedition = '2024'\n[lib]\nproc-macro = true\n",
    );
    write(
        &work.join("mac/src/lib.rs"),
        "use proc_macro::TokenStream; #[proc_macro] pub fn value(_: TokenStream) -> TokenStream { \"42u32\".parse().unwrap() }\n",
    );
    write(
        &work.join("app/Cargo.toml"),
        "[package]\nname = 'app'\nversion = '0.1.0'\nedition = '2024'\n[dependencies]\nmac = { path = '../mac' }\n",
    );
    let app = work.join("app/src/main.rs");
    write(&app, "fn main() { let _ = mac::value!(); }\n");
    let (node, _peer) = two_nodes(
        tmp.path(),
        "prefer_remote = true\ncache = false\ncache_worktrees = false",
        "cache = false",
    );
    let check = |variable: bool| {
        let mut cmd = crabfarm(&node.home);
        cmd.current_dir(&work)
            .args(["cargo", "check", "-p", "app", "--color", "never"])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_NET_OFFLINE", "true")
            .env("RUSTC_WRAPPER", "")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "")
            .env_remove("CRABFARM_BUILD_REPORT")
            .env_remove("CF_METADATA_ENV");
        if variable {
            cmd.env("CF_METADATA_ENV", "test-value");
        }
        let output = run(cmd, 120);
        assert!(output.ok, "{}\n{}", output.stderr, node_log(&node.home));
        output.stderr
    };
    let ordinary = check(false);
    assert_eq!(
        remote_ok(&node.home),
        2,
        "{ordinary}\n{}",
        node_log(&node.home)
    );
    crabfarm_management::settings::set_proc_macro_policy(
        &node.home,
        crabfarm::config::ProcMacroPolicy::Strict,
    )
    .unwrap();
    assert_eq!(
        crabfarm_management::settings::apply_proc_macro_policy(
            &node.home,
            crabfarm::config::ProcMacroPolicy::Strict
        )
        .unwrap(),
        crabfarm_management::settings::ApplyOutcome::Applied
    );
    write(&app, "fn main() { let _ = mac::value!(); /* strict */ }\n");
    let strict = check(false);
    assert_eq!(remote_ok(&node.home), 2, "{strict}");
    assert!(strict.contains("StrictProcMacro 1"), "{strict}");
    crabfarm_management::settings::set_proc_macro_policy(
        &node.home,
        crabfarm::config::ProcMacroPolicy::Sandbox,
    )
    .unwrap();
    assert_eq!(
        crabfarm_management::settings::apply_proc_macro_policy(
            &node.home,
            crabfarm::config::ProcMacroPolicy::Sandbox
        )
        .unwrap(),
        crabfarm_management::settings::ApplyOutcome::Applied
    );
    write(
        &app,
        "fn main() { let _ = mac::value!(); println!(\"{:?}\", option_env!(\"CF_METADATA_ENV\")); }\n",
    );
    let environment = check(true);
    assert_eq!(remote_ok(&node.home), 2, "{environment}");
    assert!(environment.contains("EnvDependency 1"), "{environment}");
    // The locally learned name is a local-only decision next time, never an
    // implicit permission to forward the variable to the peer.
    write(
        &app,
        "fn main() { let _ = mac::value!(); println!(\"{:?}\", option_env!(\"CF_METADATA_ENV\")); /* learned */ }\n",
    );
    let learned = check(true);
    assert_eq!(remote_ok(&node.home), 2, "{learned}");
    assert!(learned.contains("EnvDependency 1"), "{learned}");
    assert!(learned.contains("0 unused remote"), "{learned}");
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn staticlib_stays_local_with_authenticated_linking_peers() {
    library_stays_local_with_authenticated_linking_peers("staticlib", "archive_fixture.lib");
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn cdylib_stays_local_with_authenticated_linking_peers() {
    library_stays_local_with_authenticated_linking_peers("cdylib", "archive_fixture.dll");
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn dylib_stays_local_with_authenticated_linking_peers() {
    library_stays_local_with_authenticated_linking_peers("dylib", "archive_fixture.dll");
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn library_stays_local_with_authenticated_linking_peers(kind: &str, artifact: &str) {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join(format!("{kind}-workspace"));
    let target = tmp.path().join("target");
    write(
        &work.join("Cargo.toml"),
        &format!(
            "[package]\nname = 'archive_fixture'\nversion = '0.1.0'\nedition = '2024'\n[lib]\ncrate-type = ['{kind}']\n[dependencies]\nleaf = {{ path = 'leaf' }}\n[profile.dev]\nincremental = false\ndebug = 0\n"
        ),
    );
    write(
        &work.join("leaf/Cargo.toml"),
        "[package]\nname = 'leaf'\nversion = '0.1.0'\nedition = '2024'\n",
    );
    write(
        &work.join("leaf/src/lib.rs"),
        "pub fn value() -> u32 { 42 }\n",
    );
    write(
        &work.join("src/lib.rs"),
        "#[unsafe(no_mangle)] pub extern \"C\" fn archive_value() -> u32 { leaf::value() }\n",
    );
    let mut query = Command::new("rustc");
    query.args(["--print", "sysroot"]);
    let sysroot = run(query, 30);
    assert!(sysroot.ok, "{}", sysroot.stderr);
    let linker = Path::new(sysroot.stdout.trim())
        .join("lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe");
    let flags = format!(
        "-Clinker={}\u{1f}-Clink-arg=/Brepro\u{1f}-Clink-arg=/DEBUG:NONE",
        linker.display()
    );
    let (node, _peer) = two_nodes(
        tmp.path(),
        "prefer_remote = true\nremote_linking = true\ncache = false\ncache_worktrees = false",
        "remote_linking = true\ncache = false",
    );
    for expected_remote in [1, 2] {
        let mut cmd = crabfarm(&node.home);
        cmd.current_dir(&work)
            .args(["cargo", "build", "--color", "never", "-j", "1"])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_ENCODED_RUSTFLAGS", &flags)
            .env_remove("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER")
            .env("RUSTC_WRAPPER", "")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "");
        let output = run(cmd, 150);
        assert!(output.ok, "{}\n{}", output.stderr, node_log(&node.home));
        assert_eq!(
            remote_ok(&node.home),
            expected_remote,
            "only leaf may delegate"
        );
        assert!(
            output.stderr.contains("0 unused remote"),
            "{kind} must not be submitted then rejected: {}",
            output.stderr
        );
        assert!(target.join("debug").join(artifact).is_file());
        if matches!(kind, "cdylib" | "dylib") {
            assert!(target.join("debug/archive_fixture.dll.lib").is_file());
        }
        assert!(status(&node.home).contains("compile cache: off"));
        wipe(&target);
    }
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[test]
fn controlled_msvc_links_delegate_and_test_harness_runs_locally() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("link-workspace");
    let target = tmp.path().join("target");
    write(
        &work.join("Cargo.toml"),
        "[package]\nname = 'link_fixture'\nversion = '0.1.0'\nedition = '2024'\n[dependencies]\nmiddle = { path = 'middle' }\n[profile.dev]\nincremental = false\ndebug = 0\n[profile.test]\nincremental = false\ndebug = 0\n",
    );
    write(
        &work.join("middle/Cargo.toml"),
        "[package]\nname = 'middle'\nversion = '0.1.0'\nedition = '2024'\n[dependencies]\nleaf = { path = '../leaf' }\n",
    );
    write(
        &work.join("middle/src/lib.rs"),
        "pub fn value() -> u32 { leaf::value() + 1 }\n",
    );
    write(
        &work.join("leaf/Cargo.toml"),
        "[package]\nname = 'leaf'\nversion = '0.1.0'\nedition = '2024'\n",
    );
    write(
        &work.join("leaf/src/lib.rs"),
        "#[link(name = \"kernel32\")] unsafe extern \"system\" { fn GetCurrentProcessId() -> u32; }\npub fn value() -> u32 { assert_ne!(unsafe { GetCurrentProcessId() }, 0); 41 }\n",
    );
    write(
        &work.join("src/main.rs"),
        "#[deprecated(note = \"controlled link warning\")] fn old() {}\nfn main() { old(); assert_eq!(middle::value(), 42); println!(\"{}\", file!()); }\n#[test] fn local_test() { assert_eq!(middle::value(), 42); assert_eq!(file!(), \"src\\\\main.rs\"); }\n",
    );
    let query = crabfarm_compiler::toolchain::query(Path::new("rustc")).unwrap();
    assert_eq!(query.host, crabfarm_compiler::msvc_linking::TARGET);
    let mut root_cmd = Command::new("rustc");
    root_cmd.args(["--print", "sysroot"]);
    let sysroot = run(root_cmd, 30);
    assert!(sysroot.ok, "{}", sysroot.stderr);
    let linker = Path::new(sysroot.stdout.trim())
        .join("lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe");
    let flags = format!(
        "-Clinker={}\u{1f}-Clink-arg=/Brepro\u{1f}-Clink-arg=/DEBUG:NONE",
        linker.display()
    );
    let local_home = tmp.path().join("baseline-home");
    write(
        &local_home.join("config.toml"),
        "remote_linking = true\ncache_worktrees = false\n",
    );
    let command = |home: &Path, mode: &str| {
        let mut cmd = crabfarm(home);
        cmd.current_dir(&work)
            .args(["cargo", mode, "--color", "never", "-j", "1"])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_ENCODED_RUSTFLAGS", &flags)
            // This fixture supplies exactly one controlled linker in its flags.
            // Do not inherit a second linker option from the host build config.
            .env_remove("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER")
            .env("RUSTC_WRAPPER", "")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "")
            .env("CRABFARM_LOG", "debug");
        cmd
    };
    // Give the cold MSVC Cargo build on release runners enough time to finish
    // this deliberate local baseline before starting nodes to test delegation.
    let baseline = run(command(&local_home, "build"), 300);
    assert!(baseline.ok, "{}", baseline.stderr);
    let executable = target.join("debug/link_fixture.exe");
    let local_bytes = std::fs::read(&executable).unwrap();
    wipe(&target);
    let (node, mut peer) = two_nodes(
        tmp.path(),
        "prefer_remote = true\nremote_linking = true\ncache = false\ncache_worktrees = false",
        "remote_linking = true\ncache = false",
    );
    let build = run(command(&node.home, "build"), 150);
    assert!(build.ok, "{}\n{}", build.stderr, node_log(&node.home));
    assert_eq!(
        remote_ok(&node.home),
        3,
        "{}\n{}\n{}",
        build.stderr,
        node_log(&node.home),
        node_log(&peer.home)
    );
    assert!(
        build.stderr.contains("controlled link warning"),
        "{}",
        build.stderr
    );
    assert_eq!(std::fs::read(&executable).unwrap(), local_bytes);
    let binary = run(Command::new(&executable), 10);
    assert!(
        binary.ok && binary.stdout.contains("src\\main.rs"),
        "{}",
        binary.stdout
    );
    let tests = run(command(&node.home, "test"), 150);
    assert!(tests.ok, "{}\n{}", tests.stderr, node_log(&node.home));
    assert_eq!(
        remote_ok(&node.home),
        4,
        "{}\n{}",
        tests.stderr,
        node_log(&node.home)
    );
    assert!(
        tests.stdout.contains("1 passed; 0 failed"),
        "{}",
        tests.stdout
    );
    assert!(status(&node.home).contains("compile cache: off"));
    let fresh = run(command(&node.home, "test"), 120);
    assert!(fresh.ok, "{}", fresh.stderr);
    assert_eq!(remote_ok(&node.home), 4);
    wipe(&target);
    let again = run(command(&node.home, "build"), 150);
    assert!(again.ok, "{}", again.stderr);
    assert_eq!(
        remote_ok(&node.home),
        7,
        "must compile again rather than reuse a result"
    );
    // A peer which has not opted into linking must refuse the request and cause
    // a counted local fallback, even though its Rust toolchain is compatible.
    drop(peer._proc.take());
    let config = peer.home.join("config.toml");
    let text = std::fs::read_to_string(&config)
        .unwrap()
        .replace("remote_linking = true", "remote_linking = false");
    std::fs::write(config, text).unwrap();
    peer._proc = Some(start_node(&peer.home));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !status(&node.home).contains("1 of 1 peers online") {
        assert!(
            Instant::now() < deadline,
            "restarted peer did not reconnect"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    wipe(&target);
    let fallback = run(command(&node.home, "build"), 150);
    assert!(fallback.ok, "{}", fallback.stderr);
    assert_eq!(
        remote_ok(&node.home),
        9,
        "disabled peer must not execute linking"
    );
    assert!(
        status(&node.home).contains("1 remote failed"),
        "{}",
        status(&node.home)
    );
    assert!(status(&node.home).contains("compile cache: off"));
}

#[test]
fn vectorization_switches_delegate_equivalent_libraries_and_invalidate_results() {
    let _g = serial();
    let tmp = tempfile::tempdir().unwrap();
    // macOS temp folders sit under the /var -> /private/var symlink and
    // rustc reports the real cwd path, so build paths from the canonical
    // root or the identity remap below matches nothing in the local run
    // while the peer remaps to the logical spelling (CF-29).
    let root = if cfg!(unix) {
        std::fs::canonicalize(tmp.path()).unwrap()
    } else {
        tmp.path().to_path_buf()
    };
    let work = root.join("vectorization-library");
    let target = root.join("target");
    let out = target.join("release");
    write(
        &work.join("Cargo.toml"),
        "[package]\nname = 'vectorization_fixture'\nversion = '0.1.0'\nedition = '2024'\n",
    );
    let source = work.join("src/lib.rs");
    // Dynamic loops and parallel operations exercise both vectorization passes.
    let original = "pub fn sum(xs: &[u32]) -> u32 { xs.iter().copied().sum() }\npub fn add(a: [u32; 4], b: [u32; 4]) -> [u32; 4] { [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]] }\n";
    write(&source, original);
    let local_home = root.join("independent-local");
    write(&local_home.join("config.toml"), "cache_worktrees = false\n");
    let query = crabfarm_compiler::toolchain::query(Path::new("rustc")).unwrap();
    let compile = |home: &Path, flags: &[&str]| {
        std::fs::create_dir_all(&out).unwrap();
        let mut cmd = crabfarm(home);
        cmd.arg("rustc")
            .args([
                "--crate-name",
                "vectorization_fixture",
                "--crate-type=rlib",
                "--edition=2024",
                "--emit=dep-info,metadata,link",
                "--error-format=json",
                "--json=artifacts",
                "-Copt-level=3",
                "-Ccodegen-units=1",
                "-Cdebuginfo=0",
                "-Cextra-filename=-flags",
                "--target",
                &query.host,
            ])
            .arg("src/lib.rs")
            .arg("--out-dir")
            .arg(&out)
            // Match the compiler's remapped-source metadata marker in the
            // independent local run without changing compiler-visible paths.
            .arg("--remap-path-prefix")
            .arg(format!("{}={}", work.display(), work.display()))
            .args(flags)
            .current_dir(&work)
            .env("CARGO_MANIFEST_DIR", &work)
            .env("CARGO_MANIFEST_PATH", work.join("Cargo.toml"))
            .env_remove("OUT_DIR")
            .env(crabfarm::cargo_cmd::INNER_WRAPPER_ENV, "");
        let result = run(cmd, 60);
        assert!(result.ok, "{}\n{}", result.stderr, node_log(home));
        outputs(&target)
    };
    let spellings: [&[&str]; 3] = [
        &["-C", "no-vectorize-loops"],
        &["-Cno-vectorize-slp"],
        &[
            "--codegen=no-vectorize-loops",
            "--codegen",
            "no-vectorize-slp",
        ],
    ];
    let mut baselines = Vec::new();
    for flags in spellings {
        let baseline = compile(&local_home, flags);
        assert_eq!(baseline.len(), 3, "rlib, rmeta and dep-info required");
        baselines.push(baseline);
        wipe(&target);
    }
    let (node, _peer) = two_nodes(
        &root,
        "prefer_remote = true\ncache_worktrees = false",
        "cache = false",
    );
    for (index, flags) in spellings.into_iter().enumerate() {
        let actual = compile(&node.home, flags);
        assert_eq!(
            actual, baselines[index],
            "independent local outputs: {flags:?}"
        );
        assert_eq!(
            remote_ok(&node.home),
            index as u64 + 1,
            "changed flags must compile on the peer: {}",
            status(&node.home)
        );
        let before = cache(&node.home).local;
        wipe(&target);
        assert_eq!(compile(&node.home, flags), actual, "exact result replay");
        assert_eq!(remote_ok(&node.home), index as u64 + 1);
        assert_eq!(cache(&node.home).local, before + 1);
        wipe(&target);
    }
    write(&source, &original.replace(".sum()", ".sum::<u32>() + 1"));
    let changed_local = compile(&local_home, spellings[2]);
    assert_ne!(
        changed_local, baselines[2],
        "changed source affects outputs"
    );
    wipe(&target);
    assert_eq!(compile(&node.home, spellings[2]), changed_local);
    assert_eq!(
        remote_ok(&node.home),
        4,
        "changed inputs invalidate exact results"
    );
}
