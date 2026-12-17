use super::*;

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
async fn diagnostic_delivery_failure_is_not_a_completed_result() {
    use crate::node::tests::make_test_node;
    let dir = tempfile::tempdir().unwrap();
    let identity = crate::farm::create(dir.path(), "delivery-regression").unwrap();
    let node = make_test_node(dir.path(), identity, 1);
    let (mut wrapper, _wrapper_side) = duplex_link();
    // Close only the send queue; the wrapper read side remains live.
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    drop(rx);
    wrapper.tx = tx;
    let (mut link, mut peer) = duplex_link();
    let base = ClientPath::parse(crate::proto::PathStyle::Posix, "/fixture").unwrap();
    let spec = JobSpec {
        job_id: crate::proto::JobId([0; 16]),
        toolchain: crate::proto::ToolchainId {
            release: String::new(),
            commit_hash: String::new(),
            commit_date: String::new(),
            host: String::new(),
        },
        target: String::new(),
        args: vec![],
        cwd: base.clone(),
        env: vec![],
        extra_env: vec![],
        build_env: vec![],
        inputs: vec![],
        dirs: vec![],
        out_dir: base.clone(),
        crate_name: "fixture".into(),
        no_retain: true,
        needs_host: false,
        cache_paths: vec![],
        shared_cache: false,
        link_profile: None,
    };
    let info = SubmitInfo {
        repo_name: None,
        produces: vec![],
        outputs: Vec::new(),
        externs: vec![],
        input: base,
        search_dirs: vec![],
        link_libs: vec![],
    };
    peer.send(&Message::Stdout {
        line: "fixture".into(),
    })
    .await
    .unwrap();
    let end = node
        .drive_remote_inner(
            &mut wrapper,
            &mut link,
            &spec,
            &info,
            Source::Cache(Origin::Local),
            false,
            &Liveness::new(),
        )
        .await
        .unwrap();
    assert!(matches!(end, RemoteEnd::WrapperGone));
}

#[tokio::test]
async fn compile_timing_remote_requires_a_successful_accepted_job() {
    use crate::proto::{JobActivity, JobDestination, JobId, JobState, PathStyle, ToolchainId};
    for (code, started, origin, accept) in [
        (0, true, None, true),
        (1, true, None, true),
        (0, false, None, true),
        (0, true, Some(Origin::Local), true),
        (0, true, Some(Origin::Farm), true),
        (0, false, Some(Origin::Local), true),
        (0, false, Some(Origin::Farm), true),
        (0, true, Some(Origin::Local), false),
        (0, true, Some(Origin::Farm), false),
        (0, true, None, false),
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
            link_profile: None,
        };
        let info = SubmitInfo {
            repo_name: Some("crabfarm".into()),
            produces: vec![],
            outputs: Vec::new(),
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
        let cache = origin.is_some();
        let source = if let Some(origin) = origin {
            Source::Cache(origin)
        } else {
            Source::Job {
                plan: &plan,
                target: NodeId([2; 16]),
            }
        };
        let (mut link, mut peer) = duplex_link();
        let (mut wrapper, mut client) = duplex_link();
        let peer_task = tokio::spawn(async move {
            if !cache {
                assert!(matches!(
                    peer.recv().await.unwrap(),
                    Some(Message::JobRequest { repo_name: Some(name), .. }) if name == "crabfarm"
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
        *lock(&live.job) = Some(spec.job_id);
        lock(&node.activity).push(JobActivity {
            job_id: spec.job_id,
            crate_name: spec.crate_name.clone(),
            started_unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64,
            elapsed_ms: 0,
            destination: None,
            state: JobState::Queued,
            local_reason: None,
            repo_name: None,
        });
        let RemoteEnd::Done(done) = node
            .drive_remote_inner(&mut wrapper, &mut link, &spec, &info, source, false, &live)
            .await
            .unwrap()
        else {
            panic!("expected delivered result")
        };
        assert_eq!(client.recv().await.unwrap(), Some(Message::Exit { code }));
        if cache && started {
            let jobs = lock(&node.activity).snapshot();
            assert_eq!(jobs[0].destination, Some(JobDestination::Cache));
            assert_eq!(jobs[0].state, JobState::Running);
        }
        if accept && code == 0 {
            client.send(&Message::ResultAccepted).await.unwrap();
        } else {
            use tokio::io::AsyncWriteExt;
            client.stream.shutdown().await.unwrap();
        }
        let replay = origin.map(|origin| match origin {
            Origin::Local => super::super::cache::Replay::Local(Box::new(ccache::Entry {
                format: ccache::CACHE_FORMAT,
                key: ccache::cache_key(&spec).0,
                crate_name: spec.crate_name.clone(),
                created: 0,
                cache_paths: vec![],
                outputs: vec![],
                lines: vec![],
            })),
            Origin::Farm => super::super::cache::Replay::Farm,
        });
        node.after_done(&mut wrapper, &info, &live, None, done, replay)
            .await;
        peer_task.await.unwrap();
        if cache {
            let jobs = lock(&node.activity).snapshot();
            assert_eq!(jobs[0].destination, Some(JobDestination::Cache));
            assert_eq!(
                jobs[0].state,
                if accept {
                    JobState::Succeeded
                } else {
                    JobState::Disconnected
                }
            );
        }
        let counters = node.counters_snapshot();
        let count = |name: &str| {
            counters
                .iter()
                .find(|(key, _)| key == name)
                .map_or(0, |(_, v)| *v)
        };
        let measured = code == 0 && started && !cache && accept;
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

/// A link result must be complete and unambiguous before any publication,
/// even if a peer labels dep-info as an early artifact.
#[cfg(windows)]
#[tokio::test]
async fn executable_contract_rejects_incomplete_duplicate_and_companion_results() {
    use crate::proto::{JobId, PathStyle, ToolchainId};
    for case in [
        "missing",
        "duplicate",
        "case-alias",
        "pdb",
        "lib",
        "exp",
        "failed",
        "complete",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let identity = crate::farm::create(dir.path(), "output-contract").unwrap();
        let node = crate::node::tests::make_test_node(dir.path(), identity, 1);
        let cwd = ClientPath::from_local(dir.path(), dir.path()).unwrap();
        let out = ClientPath::from_local(&dir.path().join("outputs"), dir.path()).unwrap();
        let args = vec![
            "--crate-name".into(),
            "app".into(),
            "src/main.rs".into(),
            "--crate-type".into(),
            "bin".into(),
            "--emit=dep-info,link".into(),
            "--out-dir".into(),
            out.path.clone(),
            "-Clinker=C:/rust/bin/rust-lld.exe".into(),
            "-Cdebuginfo=0".into(),
            "-Clink-arg=/Brepro".into(),
            "-Clink-arg=/DEBUG:NONE".into(),
        ];
        let candidate = crate::rustc_args::classify_typed(
            &args,
            &crate::rustc_args::ClassifyOptions {
                host_triple: crabfarm_compiler::msvc_linking::TARGET,
                cwd: dir.path(),
                style: PathStyle::Windows,
                strip_incremental: false,
            },
        )
        .unwrap();
        let spec = JobSpec {
            job_id: JobId([0; 16]),
            toolchain: ToolchainId {
                release: String::new(),
                commit_hash: String::new(),
                commit_date: String::new(),
                host: crabfarm_compiler::msvc_linking::TARGET.into(),
            },
            target: crabfarm_compiler::msvc_linking::TARGET.into(),
            args: candidate.args.clone(),
            cwd,
            env: vec![],
            extra_env: vec![],
            build_env: vec![],
            inputs: vec![],
            dirs: vec![],
            out_dir: out.clone(),
            crate_name: "app".into(),
            no_retain: true,
            needs_host: true,
            cache_paths: vec![],
            shared_cache: false,
            link_profile: Some(BlobHash([0; 32])),
        };
        let info = SubmitInfo {
            repo_name: None,
            produces: vec![],
            outputs: candidate.artifacts.required.clone(),
            externs: vec![],
            input: candidate.input,
            search_dirs: vec![],
            link_libs: vec![],
        };
        let exe = info.outputs[0].clone();
        let dep = info.outputs[1].clone();
        let mut files = vec![dep.clone()];
        match case {
            "missing" => {}
            "duplicate" => files.extend([exe.clone(), exe.clone()]),
            "case-alias" => files.extend([
                exe.clone(),
                ClientPath::parse(PathStyle::Windows, &exe.path.to_uppercase()).unwrap(),
            ]),
            "complete" | "failed" => files.push(exe.clone()),
            extension => files.extend([
                exe.clone(),
                ClientPath::parse(
                    PathStyle::Windows,
                    &format!("{}\\app.{extension}", out.path),
                )
                .unwrap(),
            ]),
        }
        let (mut link, mut peer) = duplex_link();
        let (mut wrapper, mut client) = duplex_link();
        let plan = Plan {
            spec: spec.clone(),
            targets: vec![],
            files: Default::default(),
            pending: Default::default(),
        };
        let feeder = tokio::spawn(async move {
            assert!(matches!(
                peer.recv().await.unwrap(),
                Some(Message::JobRequest { .. })
            ));
            for (index, path) in files.into_iter().enumerate() {
                let data = format!("output-{index}").into_bytes();
                let hash = BlobHash::of(&data);
                peer.send(&Message::Output {
                    path: path.clone(),
                    hash,
                    size: data.len() as u64,
                })
                .await
                .unwrap();
                for (offset, last, data) in cas::chunks(&data) {
                    peer.send(&Message::BlobChunk {
                        hash,
                        offset,
                        last,
                        data,
                    })
                    .await
                    .unwrap();
                }
                // Misleading early notices must not let a partial result escape.
                if index == 0 && case != "missing" {
                    peer.send(&Message::Stderr {
                        line: serde_json::json!({
                            "artifact": path.path, "emit": "dep-info"
                        })
                        .to_string(),
                    })
                    .await
                    .unwrap();
                }
            }
            peer.send(&Message::Exit {
                code: if case == "failed" { 1 } else { 0 },
            })
            .await
            .unwrap();
        });
        let result = node
            .drive_remote_inner(
                &mut wrapper,
                &mut link,
                &spec,
                &info,
                Source::Job {
                    plan: &plan,
                    target: NodeId([1; 16]),
                },
                false,
                &Liveness::new(),
            )
            .await;
        if case == "complete" {
            let RemoteEnd::Done(done) = result.unwrap() else {
                panic!("complete link refused")
            };
            let first = client.recv().await.unwrap().unwrap();
            assert!(matches!(first, Message::PublishOutput { early: false, .. }));
            let second = client.recv().await.unwrap().unwrap();
            assert!(matches!(
                second,
                Message::PublishOutput { early: false, .. }
            ));
            assert!(matches!(
                client.recv().await.unwrap(),
                Some(Message::Stderr { .. })
            ));
            assert_eq!(
                client.recv().await.unwrap(),
                Some(Message::Exit { code: 0 })
            );
            drop(done);
        } else if case == "failed" {
            let RemoteEnd::Done(done) = result.unwrap() else {
                panic!("failed link was not delivered")
            };
            assert_eq!(
                client.recv().await.unwrap(),
                Some(Message::Exit { code: 1 })
            );
            drop(done);
        } else {
            assert!(result.is_err(), "{case} result accepted");
            assert!(
                tokio::time::timeout(Duration::from_millis(50), client.recv())
                    .await
                    .is_err(),
                "{case} result published or announced before rejection"
            );
        }
        assert!(!exe.to_local().exists() && !dep.to_local().exists());
        if out.to_local().exists() {
            assert_eq!(
                std::fs::read_dir(out.to_local()).unwrap().count(),
                0,
                "staging leaked for {case}"
            );
        }
        feeder.await.unwrap();
    }
}
