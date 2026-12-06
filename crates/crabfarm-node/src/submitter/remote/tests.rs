use super::*;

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

#[tokio::test]
async fn compile_timing_remote_excludes_failed_unstarted_and_cached_jobs() {
    use crate::proto::{JobId, PathStyle, ToolchainId};
    for (code, started, cache) in [
        (0, true, false),
        (1, true, false),
        (0, false, false),
        (0, true, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "timing", "peer");
        let node = crate::node::tests::make_test_node(dir.path(), id, 1);
        let path = |s: &str| ClientPath::parse(PathStyle::Posix, s).unwrap();
        let spec = JobSpec {
            job_id: JobId([1; 16]),
            toolchain: ToolchainId {
                release: "fixture".into(),
                commit_hash: "fixture".into(),
                commit_date: "fixture".into(),
                host: "fixture".into(),
            },
            target: "fixture".into(),
            crate_name: "fixture".into(),
            args: vec![],
            cwd: path("/src"),
            env: vec![],
            extra_env: vec![],
            build_env: vec![],
            inputs: vec![],
            dirs: vec![],
            out_dir: path("/out"),
            no_retain: true,
            needs_host: false,
            cache_paths: vec![],
            shared_cache: false,
        };
        let info = SubmitInfo {
            produces: vec![],
            externs: vec![],
            input: path("/src/lib.rs"),
            search_dirs: vec![],
            link_libs: vec![],
        };
        let plan = Plan {
            spec: spec.clone(),
            targets: vec![],
            files: Default::default(),
            pending: Default::default(),
        };
        let source = if cache {
            Source::Cache(Origin::Local)
        } else {
            Source::Job {
                plan: &plan,
                target: NodeId([2; 16]),
            }
        };
        let (mut link, mut peer) = duplex_link();
        let (mut wrapper, _client) = duplex_link();
        let peer_task = tokio::spawn(async move {
            if !cache {
                assert!(matches!(
                    peer.recv().await.unwrap(),
                    Some(Message::JobRequest { .. })
                ));
            }
            if started {
                peer.send(&Message::Started).await.unwrap();
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            peer.send(&Message::Exit { code }).await.unwrap();
        });
        let package = dir.path().join("package");
        std::fs::create_dir(&package).unwrap();
        std::fs::write(package.join("lib.rs"), b"pub fn test() {}").unwrap();
        let live = Liveness::with_package_root(Some(package));
        assert!(matches!(
            node.drive_remote_inner(&mut wrapper, &mut link, &spec, &info, source, false, &live)
                .await
                .unwrap(),
            RemoteEnd::Done(_)
        ));
        peer_task.await.unwrap();
        let counters = node.counters_snapshot();
        let count = |name: &str| {
            counters
                .iter()
                .find(|(key, _)| key == name)
                .map_or(0, |(_, v)| *v)
        };
        let measured = code == 0 && started && !cache;
        assert_eq!(count("compile_remote_samples"), u64::from(measured));
        assert_eq!(
            count("compile_remote_source.small.samples"),
            u64::from(measured)
        );
        assert_eq!(
            count("compile_remote_source.small.bytes"),
            if measured { 16 } else { 0 }
        );
        if measured {
            assert!(count("compile_remote_ms") >= 20);
        } else {
            assert_eq!(count("compile_remote_ms"), 0);
        }
    }
}
