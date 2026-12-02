#[test]
fn relay_rejects_diagnostics_over_the_job_budget() {
    let mut relay = super::Relay::default();
    let line = "x".repeat(1024 * 1024);
    let mut rejected = false;
    for _ in 0..80 {
        if relay
            .offer(
                crate::proto::Message::Stdout { line: line.clone() },
                crate::proto::PathStyle::Posix,
            )
            .is_err()
        {
            rejected = true;
            break;
        }
    }
    assert!(rejected, "unbounded diagnostic stream accepted");
}
/// CF-29: the cause of a remote failure is the first `error` diagnostic.
#[test]
fn first_error_message_picks_errors_only() {
    let warn = r#"{"level":"warning","message":"unused variable"}"#;
    let err = r#"{"level":"error","message":"couldn't read `x.rs`: path too long"}"#;
    assert_eq!(super::first_error_message(warn), None);
    assert_eq!(
        super::first_error_message(err).as_deref(),
        Some("couldn't read `x.rs`: path too long")
    );
    assert_eq!(
        super::first_error_message("error: linking failed").as_deref(),
        Some("error: linking failed")
    );
    assert_eq!(super::first_error_message("note: hi"), None);
    // An artifact notice has no level.
    assert_eq!(
        super::first_error_message(r#"{"artifact":"a","emit":"link"}"#),
        None
    );
}

/// CF-28: a local run that happened because the crate failed remotely or
/// the wrapper rejected the remote result is not cached; the ordinary
/// reasons are.
#[test]
fn local_results_of_crates_with_hidden_inputs_are_not_stored() {
    use LocalReason::*;
    for r in [RemoteCompileErrorRetry, EnvDependency] {
        assert!(!stores_local_result(r), "{r:?}");
    }
    for r in [
        NoPeer,
        PeersBusy,
        LocalSlotFree,
        RemoteFailed,
        SandboxPathInOutput,
        NotEligible,
    ] {
        assert!(stores_local_result(r), "{r:?}");
    }
}

/// CF-27 F4: one dead address never costs more than the deadline, and a
/// live address wins at once even when others hang.
#[tokio::test]
async fn the_first_connect_to_answer_wins_and_the_rest_are_cancelled() {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut race = race_first(
        vec!["dead1".into(), "live".into(), "dead2".into()],
        deadline,
        Duration::ZERO,
        |a: String| async move {
            if a == "live" {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Some(7u32)
            } else {
                tokio::time::sleep(Duration::from_secs(3600)).await;
                None
            }
        },
    );
    let started = Instant::now();
    let (addr, v) = race.next().await.unwrap();
    assert_eq!((addr.as_str(), v), ("live", 7));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn all_addresses_dead_ends_at_the_deadline_not_per_address() {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    let addrs: Vec<String> = (0..16).map(|i| format!("a{i}")).collect();
    let mut race = race_first(addrs, deadline, Duration::ZERO, |_a: String| async {
        tokio::time::sleep(Duration::from_secs(3600)).await;
        None::<u32>
    });
    let started = Instant::now();
    assert!(race.next().await.is_none());
    // Sequentially this would be 16 attempts; here it is one deadline.
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn failed_addresses_are_skipped_and_the_head_start_favours_the_first() {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut race = race_first(
        vec!["good".into(), "other".into()],
        deadline,
        Duration::from_millis(200),
        |a: String| async move { (a == "good" || a == "other").then_some(1u8) },
    );
    let (first, _) = race.next().await.unwrap();
    assert_eq!(first, "good");
    let (second, _) = race.next().await.unwrap();
    assert_eq!(second, "other");
    assert!(race.next().await.is_none());
}

use super::*;
use crate::proto::PathStyle;

fn win(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Windows, s).unwrap()
}

fn posix(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Posix, s).unwrap()
}

#[test]
fn output_inside_out_dir_is_allowed() {
    let out = win(r"C:\proj\target\release\deps");
    assert!(output_allowed(
        &out,
        &[],
        &win(r"C:\proj\target\release\deps\libx-1.rlib")
    ));
    assert!(output_allowed(
        &out,
        &[],
        &win(r"C:\proj\target\release\deps\sub\x.d")
    ));
    // Windows paths compare case-insensitively.
    assert!(output_allowed(
        &out,
        &[],
        &win(r"c:\PROJ\target\release\deps\x.rmeta")
    ));
}

#[test]
fn output_outside_out_dir_is_refused() {
    let out = win(r"C:\proj\target\release\deps");
    assert!(!output_allowed(
        &out,
        &[],
        &win(r"C:\proj\target\release\deps2\x.rlib")
    ));
    assert!(!output_allowed(&out, &[], &win(r"C:\proj\src\lib.rs")));
    assert!(!output_allowed(
        &out,
        &[],
        &win(r"D:\proj\target\release\deps\x.rlib")
    ));
    assert!(!output_allowed(&out, &[], &out));
}

#[test]
fn hand_built_paths_with_dot_dot_are_refused() {
    let out = win(r"C:\proj\target\deps");
    let evil = ClientPath {
        style: PathStyle::Windows,
        path: r"C:\proj\target\deps\..\..\src\lib.rs".into(),
    };
    assert!(!output_allowed(&out, &[], &evil));
    let rel = ClientPath {
        style: PathStyle::Windows,
        path: r"deps\x.rlib".into(),
    };
    assert!(!output_allowed(&out, &[], &rel));
}

#[test]
fn produced_files_outside_out_dir_are_allowed_exactly() {
    let out = posix("/p/target/deps");
    let extra = posix("/p/other/x.rlib");
    assert!(output_allowed(&out, std::slice::from_ref(&extra), &extra));
    assert!(!output_allowed(
        &out,
        std::slice::from_ref(&extra),
        &posix("/p/other/y.rlib")
    ));
}

#[test]
fn path_style_mismatch_is_refused() {
    let out = posix("/p/target/deps");
    assert!(!output_allowed(&out, &[], &win(r"C:\p\target\deps\x.rlib")));
}

#[test]
fn prefix_matching_is_component_wise() {
    let prefixes = vec![r"C:\secret".to_string(), "not a path".to_string()];
    assert!(under_prefix(&prefixes, &win(r"C:\secret\proj\src\lib.rs")));
    assert!(!under_prefix(&prefixes, &win(r"C:\secrets\proj")));
    assert!(!under_prefix(&prefixes, &win(r"C:\other")));
}

#[test]
fn staged_outputs_appear_only_on_commit_and_vanish_when_discarded() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (
        d.path().join("deps").join("liba.rlib"),
        d.path().join("deps").join("liba.rmeta"),
    );
    let names = |dir: &std::path::Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    let mut st = Staged::default();
    st.add(posix("/a"), write_temp(&a, b"rlib").unwrap(), a.clone());
    st.add(posix("/b"), write_temp(&b, b"rmeta").unwrap(), b.clone());
    assert!(
        !a.exists() && !b.exists(),
        "staged files must not be at their destination"
    );
    // A tainted job: everything staged is deleted, nothing is written.
    st.discard();
    assert!(
        names(&d.path().join("deps")).is_empty(),
        "{:?}",
        names(&d.path().join("deps"))
    );
    // Dropping staged files (error path) cleans up as well.
    {
        let mut lost = Staged::default();
        lost.add(posix("/a"), write_temp(&a, b"x").unwrap(), a.clone());
    }
    assert!(names(&d.path().join("deps")).is_empty());
    // A good job: both files are moved into place.
    let mut ok = Staged::default();
    ok.add(posix("/a"), write_temp(&a, b"rlib").unwrap(), a.clone());
    ok.add(posix("/b"), write_temp(&b, b"rmeta").unwrap(), b.clone());
    ok.commit().unwrap();
    assert_eq!(std::fs::read(&a).unwrap(), b"rlib");
    assert_eq!(
        names(&d.path().join("deps")),
        vec!["liba.rlib", "liba.rmeta"]
    );
}

fn notice(path: &str, emit: &str) -> Message {
    let line = serde_json::json!({ "artifact": path, "emit": emit }).to_string();
    Message::Stderr { line }
}

fn stage(r: &mut Relay, dir: &std::path::Path, name: &str, data: &[u8]) -> (PathBuf, String) {
    let dest = dir.join(name);
    let client = ClientPath::from_local(&dest, dir).expect("client path");
    let text = client.path.clone();
    r.staged
        .add(client, write_temp(&dest, data).unwrap(), dest.clone());
    (dest, text)
}

fn style_of(dir: &std::path::Path) -> crate::proto::PathStyle {
    ClientPath::from_local(dir, dir).expect("client path").style
}

/// CF-16: the metadata is in place and its notice goes out while the job
/// is still running; the link artifact and everything after it waits for
/// `Exit`, files first.
#[test]
fn clean_metadata_is_relayed_before_exit_and_the_rest_waits() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let (meta, meta_c) = stage(&mut r, d.path(), "libx.rmeta", b"meta");
    let (rlib, rlib_c) = stage(&mut r, d.path(), "libx.rlib", b"rlib");
    assert!(!meta.exists());

    let out = r
        .offer(notice(&meta_c, "metadata"), style)
        .unwrap()
        .expect("metadata notice goes out at once");
    assert!(out.1, "counted as an early notice");
    assert_eq!(std::fs::read(&meta).unwrap(), b"meta");
    assert!(!rlib.exists(), "the link output is still staged");

    // A diagnostic after the metadata keeps its place in line.
    let w = Message::Stderr {
        line: "warning: x".into(),
    };
    assert!(r.offer(w, style).unwrap().is_some());

    // The link notice is not early: it and later frames are held.
    assert!(r.offer(notice(&rlib_c, "link"), style).unwrap().is_none());
    let late = Message::Stderr {
        line: "warning: y".into(),
    };
    assert!(r.offer(late, style).unwrap().is_none());
    assert!(!rlib.exists());

    let held = r.finish(true).unwrap();
    assert_eq!(held.len(), 2);
    assert_eq!(std::fs::read(&rlib).unwrap(), b"rlib");
}

/// A notice whose file is not staged is never relayed early: cargo must
/// not see a notice before its file exists.
#[test]
fn a_notice_without_its_staged_file_is_held() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let ghost = ClientPath::from_local(&d.path().join("libghost.rmeta"), d.path()).unwrap();
    assert!(
        r.offer(notice(&ghost.path, "metadata"), style)
            .unwrap()
            .is_none()
    );
    assert_eq!(r.held.len(), 1);
}

/// CF-25: a notice a peer repeats is dropped, early or held, so cargo never
/// releases the dependents of a crate twice.
#[test]
fn a_repeated_artifact_notice_is_dropped() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let (_meta, meta_c) = stage(&mut r, d.path(), "libz.rmeta", b"meta");
    let (_rlib, rlib_c) = stage(&mut r, d.path(), "libz.rlib", b"rlib");
    assert!(
        r.offer(notice(&meta_c, "metadata"), style)
            .unwrap()
            .is_some()
    );
    assert!(
        r.offer(notice(&meta_c, "metadata"), style)
            .unwrap()
            .is_none(),
        "the second metadata notice must not reach the wrapper"
    );
    assert!(r.held.is_empty(), "and it is not held for later either");
    // A different kind for the same file is a different notice.
    assert!(r.offer(notice(&rlib_c, "link"), style).unwrap().is_none());
    assert_eq!(r.held.len(), 1);
    assert!(r.offer(notice(&rlib_c, "link"), style).unwrap().is_none());
    assert_eq!(r.held.len(), 1, "a repeated held notice is dropped too");
}

/// CF-25: a notice whose keys use a JSON unicode escape is still a notice:
/// its file is staged and checked like any other, and it is not passed
/// through as ordinary stderr.
#[test]
fn an_escaped_artifact_key_is_still_a_notice() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let (meta, meta_c) = stage(&mut r, d.path(), "libq.rmeta", b"meta");
    let bs = char::from(92u8);
    let line = serde_json::json!({ "emit": "metadata", "artifact": meta_c }).to_string();
    let line = line.replace("\"artifact\"", &format!("\"{bs}u0061rtifact\""));
    assert!(line.contains("u0061rtifact"));
    let out = r
        .offer(Message::Stderr { line }, style)
        .unwrap()
        .expect("an early notice for a staged file goes out");
    assert!(out.1, "it was handled as an artifact notice");
    assert_eq!(std::fs::read(&meta).unwrap(), b"meta");
}

/// CF-10 with CF-16: after a taint nothing staged is written and nothing
/// held is relayed; only what was committed early stays.
#[test]
fn taint_after_an_early_metadata_keeps_only_the_clean_early_file() {
    let d = tempfile::tempdir().unwrap();
    let style = style_of(d.path());
    let mut r = Relay::default();
    let (meta, meta_c) = stage(&mut r, d.path(), "liby.rmeta", b"meta");
    let (rlib, rlib_c) = stage(&mut r, d.path(), "liby.rlib", b"tainted");
    assert!(
        r.offer(notice(&meta_c, "metadata"), style)
            .unwrap()
            .is_some()
    );
    assert!(r.offer(notice(&rlib_c, "link"), style).unwrap().is_none());
    r.taint();
    assert!(meta.exists());
    assert!(!rlib.exists());
    assert!(r.held.is_empty());
    let names: Vec<_> = std::fs::read_dir(d.path()).unwrap().collect();
    assert_eq!(names.len(), 1, "no temporary file is left");
}

/// CF-19: a job stages at most `MAX_OUTPUT_FILES` files and
/// `MAX_OUTPUT_BYTES` bytes; the first output over a limit ends the job
/// (which then reruns locally and leaves nothing staged behind).
#[test]
fn staged_outputs_are_capped_by_count_and_size() {
    let mut b = OutputBudget::default();
    for _ in 0..MAX_OUTPUT_FILES {
        b.admit(1).unwrap();
    }
    assert!(b.admit(0).is_err(), "file number {}", MAX_OUTPUT_FILES + 1);

    let mut b = OutputBudget::default();
    b.admit(MAX_OUTPUT_BYTES - 10).unwrap();
    b.admit(10).unwrap();
    assert!(b.admit(1).is_err(), "one byte over the total");
    let mut b = OutputBudget::default();
    assert!(b.admit(u64::MAX).is_err(), "no overflow");
    assert!(b.admit(MAX_OUTPUT_BYTES + 1).is_err());
}

/// CF-19: an upload to a peer that does not read ends at the deadline
/// instead of waiting for room in the queue for ever.
#[tokio::test]
async fn an_upload_to_a_peer_that_never_reads_hits_the_deadline() {
    use crate::transport::FramedConn;
    // The peer end is kept open and never read: the 64 KiB pipe fills up
    // and the queue behind it after a few frames.
    let (a, _peer) = tokio::io::duplex(64 * 1024);
    let link = Link::new(FramedConn::new(a));
    let deadline = Instant::now() + Duration::from_millis(300);
    let started = Instant::now();
    let mut result = Ok(());
    for _ in 0..1000 {
        let m = Message::BlobChunk {
            hash: BlobHash([0; 32]),
            offset: 0,
            last: false,
            data: vec![0u8; 256 * 1024],
        };
        result = send_by(&link, m, deadline).await;
        if result.is_err() {
            break;
        }
    }
    let err = result.expect_err("the upload must not wait for ever");
    assert!(format!("{err:#}").contains("deadline"), "{err:#}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

fn duplex_link() -> (Link, crate::transport::FramedConn<tokio::io::DuplexStream>) {
    use crate::transport::FramedConn;
    let (a, b) = tokio::io::duplex(64 * 1024);
    (Link::new(FramedConn::new(a)), FramedConn::new(b))
}

/// CF-25: a peer that sends nothing is given up on after the idle limit,
/// and a quiet but open connection is not mistaken for a closed one.
#[tokio::test]
async fn a_silent_peer_ends_the_job_at_the_idle_limit() {
    let (mut link, _peer) = duplex_link();
    let started = Instant::now();
    let err = next_frame_within(
        &mut link,
        Instant::now() + Duration::from_secs(60),
        Duration::from_millis(200),
    )
    .await
    .unwrap_err();
    assert!(format!("{err:#}").contains("peer silent"), "{err:#}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// CF-25: frames that keep coming (stderr trickled one line per beat) reset
/// the idle limit but cannot extend the overall deadline.
#[tokio::test]
async fn a_peer_that_trickles_frames_cannot_outlive_the_job_deadline() {
    let (mut link, mut peer) = duplex_link();
    let feeder = tokio::spawn(async move {
        loop {
            if peer.send(&Message::Keepalive).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let deadline = Instant::now() + Duration::from_millis(500);
    let result = loop {
        match next_frame_within(&mut link, deadline, Duration::from_millis(300)).await {
            Ok(_) => {}
            Err(e) => break e,
        }
    };
    feeder.abort();
    assert!(
        format!("{result:#}").contains("overall deadline"),
        "{result:#}"
    );
    assert!(Instant::now() < deadline + Duration::from_secs(2));
}

/// CF-25: the wrapper hears keepalives while the node waits for a peer slot
/// or a local one, and while a peer is demonstrably alive; not once a peer
/// went quiet, and not after the wrapper was told to run rustc itself.
#[test]
fn keepalive_to_the_wrapper_needs_a_live_job() {
    let live = Liveness::new();
    assert!(
        live.keepalive_due(),
        "no remote attempt: the node is just busy"
    );
    live.set_remote(true);
    assert!(live.keepalive_due(), "peer heard from just now");
    // Age the last frame by hand: 31 s ago.
    let aged = Liveness {
        job: std::sync::Mutex::new(None),
        base: Instant::now() - Duration::from_secs(40),
        last_ms: AtomicU64::new(9_000),
        remote: AtomicBool::new(true),
        stopped: AtomicBool::new(false),
    };
    assert!(!aged.keepalive_due(), "peer silent for 31 s");
    aged.touch();
    assert!(aged.keepalive_due(), "a frame arrived");
    aged.remote.store(false, Ordering::SeqCst);
    aged.stopped.store(true, Ordering::SeqCst);
    assert!(!aged.keepalive_due(), "the wrapper runs rustc itself");
}

#[test]
fn atomic_write_replaces_and_leaves_no_temp_files() {
    let d = tempfile::tempdir().unwrap();
    let dest = d.path().join("deps").join("a.rlib");
    write_atomic(&dest, b"one").unwrap();
    write_atomic(&dest, b"two").unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"two");
    let names: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1);
}

#[test]
fn is_proc_macro_crate_matches_split_and_equals_forms() {
    let make = |args: &[&str]| JobSpec {
        job_id: JobId([1; 16]),
        toolchain: crate::proto::ToolchainId {
            release: "1.99.0".into(),
            commit_hash: "0".repeat(40),
            commit_date: "2026-10-13".into(),
            host: "x86_64-pc-windows-msvc".into(),
        },
        target: "x86_64-pc-windows-msvc".into(),
        crate_name: "m".into(),
        args: args
            .iter()
            .map(|s| crate::proto::Arg::Plain((*s).into()))
            .collect(),
        env: Vec::new(),
        extra_env: Vec::new(),
        build_env: Vec::new(),
        cwd: posix("/p"),
        out_dir: posix("/p/target/deps"),
        inputs: Vec::new(),
        dirs: Vec::new(),
        no_retain: false,
        needs_host: false,
    };
    assert!(is_proc_macro_crate(&make(&["--crate-type", "proc-macro"])));
    assert!(is_proc_macro_crate(&make(&["--crate-type=proc-macro"])));
    assert!(is_proc_macro_crate(&make(&["--crate-type=lib,proc-macro"])));
    assert!(!is_proc_macro_crate(&make(&["--crate-type", "lib"])));
    assert!(!is_proc_macro_crate(&make(&["--crate-type=rlib"])));
}

#[test]
fn working_peer_tolerates_one_transient_connect_failure() {
    let mut f = 0;
    assert!(
        record_connect_failure(Reach::Untried, &mut f),
        "untried peer fails on first error"
    );
    let mut f = 0;
    assert!(
        !record_connect_failure(Reach::DialBack, &mut f),
        "working DialBack peer survives one blip"
    );
    assert_eq!(f, 1);
    assert!(
        record_connect_failure(Reach::DialBack, &mut f),
        "second consecutive failure marks Failing"
    );
    assert_eq!(f, 2);
    let mut f = 0;
    assert!(
        !record_connect_failure(Reach::Direct, &mut f),
        "working Direct peer survives one blip"
    );
    assert!(record_connect_failure(Reach::Direct, &mut f));
}

/// CF-44 (M2): `unknown_dep.*` counters must only increment when a job
/// actually falls back with `LocalReason::UnknownDependency`, never when
/// `plan()` returns `NoPeer` or `LocalSlotFree`.
#[tokio::test]
async fn unknown_dep_counters_only_increment_on_unknown_dependency_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("node");
    let id = crate::farm::create(&dir, "sub").unwrap();
    let node = crate::node::tests::make_test_node(&dir, id, 4);
    let tc = crate::proto::ToolchainId {
        release: "1.99.0".into(),
        commit_hash: "0".repeat(40),
        commit_date: "2026-10-13".into(),
        host: "x86_64-pc-windows-msvc".into(),
    };
    let spec = JobSpec {
        job_id: JobId([9; 16]),
        toolchain: tc.clone(),
        target: "x86_64-pc-windows-msvc".into(),
        crate_name: "demo".into(),
        args: Vec::new(),
        env: Vec::new(),
        extra_env: Vec::new(),
        build_env: Vec::new(),
        cwd: posix("/p"),
        out_dir: posix("/p/target/deps"),
        inputs: Vec::new(),
        dirs: Vec::new(),
        no_retain: false,
        needs_host: false,
    };
    let info = SubmitInfo {
        produces: Vec::new(),
        externs: Vec::new(),
        input: posix("/p/src/lib.rs"),
        search_dirs: Vec::new(),
        link_libs: Vec::new(),
    };
    let dep = posix("/p/target/deps/libfoo-1.rlib");

    // 1. No online peer: plan returns NoPeer and leaves unknown_dep.* at 0.
    let r = node
        .plan(
            spec.clone(),
            &info,
            Some(Err(PrepError::UnknownDep(
                crate::depgraph::Unknown::NotRecorded(dep.clone()),
            ))),
        )
        .await;
    assert!(matches!(r, Err(LocalReason::NoPeer)));
    let snap = node.counters_snapshot();
    assert!(!snap.iter().any(|(k, _)| k.starts_with("unknown_dep.")));

    // 2. Add an online eligible peer with free slots: plan now consumes the
    // prepared UnknownDep and increments unknown_dep.changed.
    let peer_id = NodeId([0xaa; 16]);
    {
        let mut st = crate::node::PeerState::new_for_test(peer_id, "worker");
        st.conns = 1;
        st.status = Some(crate::proto::Status {
            node_id: peer_id,
            node_name: "worker".into(),
            host_triple: "x86_64-pc-windows-msvc".into(),
            slots_total: 8,
            slots_busy: 0,
            queue_len: 0,
            speed: 100,
            toolchains: vec![tc],
            targets: vec![vec!["x86_64-pc-windows-msvc".into()]],
            accepting: true,
        });
        lock(&node.peers).insert(peer_id, st);
    }
    let r2 = node
        .plan(
            spec,
            &info,
            Some(Err(PrepError::UnknownDep(
                crate::depgraph::Unknown::Changed(dep),
            ))),
        )
        .await;
    assert!(matches!(r2, Err(LocalReason::UnknownDependency)));
    let changed = node
        .counters_snapshot()
        .into_iter()
        .find(|(k, _)| k == "unknown_dep.changed")
        .map(|(_, v)| v)
        .unwrap_or(0);
    assert_eq!(changed, 1);
}
