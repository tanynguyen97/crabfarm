use super::*;

#[tokio::test]
async fn shutdown_releases_a_slot_waiting_for_job_request() {
    let dir = tempfile::tempdir().unwrap();
    let identity = crate::farm::create(dir.path(), "fixture").unwrap();
    let node = crate::node::tests::make_test_node(dir.path(), identity, 1);
    let (link, mut client) = pair();
    let child = node.clone();
    let job_id = JobId([1; 16]);
    let job = node
        .tasks
        .spawn(async move { child.serve_job(NodeId([2; 16]), link, job_id).await });
    assert!(matches!(
        client.recv().await.unwrap(),
        Some(Message::Reserved { .. })
    ));
    assert_eq!(node.serving.load(std::sync::atomic::Ordering::SeqCst), 1);
    tokio::time::timeout(Duration::from_secs(1), node.tasks.finish())
        .await
        .unwrap();
    assert!(job.await.unwrap().is_none());
    assert_eq!(node.serving.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn shutdown_cancels_an_incomplete_blob_upload_and_releases_pins() {
    let dir = tempfile::tempdir().unwrap();
    let identity = crate::farm::create(dir.path(), "fixture").unwrap();
    let node = crate::node::tests::make_test_node(dir.path(), identity, 1);
    let (link, mut client) = pair();
    let child = node.clone();
    // Exercise the upload phase directly under the connection task scope.
    let (spec, hash) = spec_with(b"pending input");
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let task = node.tasks.spawn(async move {
        let _pin = child.store.pin(NodeId([2; 16]), [hash]);
        let _ = started_tx.send(());
        let mut link = link;
        child
            .receive_blobs(&mut link, NodeId([2; 16]), &[7; 32], &spec, &[hash])
            .await
    });
    started_rx.await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), node.tasks.finish())
        .await
        .unwrap();
    assert!(task.await.unwrap().is_none());
    assert!(
        tokio::time::timeout(Duration::from_secs(1), client.recv())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
}
use crate::proto::{ClientPath, InputFile, PathStyle, ToolchainId};
use crate::transport::FramedConn;

fn pair() -> (Link, FramedConn<tokio::io::DuplexStream>) {
    let (a, b) = tokio::io::duplex(1 << 20);
    (Link::new(FramedConn::new(a)), FramedConn::new(b))
}

fn spec_with(data: &[u8]) -> (JobSpec, BlobHash) {
    let hash = BlobHash::of(data);
    let p = ClientPath::parse(PathStyle::Posix, "/w/a.rs").unwrap();
    let spec = JobSpec {
        job_id: JobId([1; 16]),
        toolchain: ToolchainId {
            release: "1".into(),
            commit_hash: "a".into(),
            commit_date: "d".into(),
            host: "h".into(),
        },
        target: "t".into(),
        args: Vec::new(),
        cwd: p.clone(),
        env: Vec::new(),
        extra_env: Vec::new(),
        build_env: Vec::new(),
        inputs: vec![InputFile {
            path: p.clone(),
            hash,
            size: data.len() as u64,
            executable: false,
        }],
        dirs: Vec::new(),
        out_dir: p,
        crate_name: "x".into(),
        no_retain: false,
        needs_host: false,
        cache_paths: Vec::new(),
        shared_cache: false,
        link_profile: None,
    };
    (spec, hash)
}

/// CF-19: valid chunks, each well inside the per-frame wait, that add up to
/// more than the overall deadline are cut off.
#[tokio::test]
async fn an_upload_that_keeps_going_past_the_deadline_is_refused() {
    // Many tiny blobs are not possible with one input; use one blob whose
    // chunks arrive one per 150 ms and whose end never comes within 500 ms.
    let data = vec![1u8; 3 * crate::proto::CHUNK_SIZE];
    let (spec, hash) = spec_with(&data);
    let (mut link, mut peer) = pair();
    let feeder = tokio::spawn(async move {
        for (offset, last, chunk) in crate::cas::chunks(&data) {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let m = Message::BlobChunk {
                hash,
                offset,
                last,
                data: chunk,
            };
            if peer.send(&m).await.is_err() {
                return;
            }
        }
        // Keep the connection open.
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let r = receive_blobs_into(
        &mut link,
        &spec,
        &[hash],
        Duration::from_secs(30),
        Duration::from_millis(500),
        |_, _| std::future::ready(Ok(())),
    )
    .await;
    feeder.abort();
    let err = format!("{:#}", r.unwrap_err());
    assert!(err.contains("deadline"), "{err}");
}

#[tokio::test]
async fn a_prompt_upload_completes() {
    let data = vec![3u8; 100];
    let (spec, hash) = spec_with(&data);
    let (mut link, mut peer) = pair();
    for (offset, last, chunk) in crate::cas::chunks(&data) {
        peer.send(&Message::BlobChunk {
            hash,
            offset,
            last,
            data: chunk,
        })
        .await
        .unwrap();
    }
    let mut got = Vec::new();
    receive_blobs_into(
        &mut link,
        &spec,
        &[hash],
        Duration::from_secs(5),
        Duration::from_secs(5),
        |h, plain| {
            got.push((h, plain));
            std::future::ready(Ok(()))
        },
    )
    .await
    .unwrap();
    assert_eq!(got, vec![(hash, data)]);
}

#[test]
fn retention_change_removes_completed_job_inputs_after_the_last_pin() {
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "worker", "peer");
    let node = crate::node::tests::make_test_node(dir.path(), id, 1);
    let owner = node.id.node_id;
    let hash = BlobHash::of(b"active input");
    node.store
        .put(owner, &node.id.blob_key, &hash, b"active input")
        .unwrap();
    let inputs = [crate::proto::InputFile {
        path: crate::proto::ClientPath::parse(crate::proto::PathStyle::Posix, "/input.rs").unwrap(),
        hash,
        size: 12,
        executable: false,
    }];
    let pin = node.store.pin(owner, [hash]);
    let retention = InputRetention {
        node: &node,
        owner,
        inputs: &inputs,
        no_retain: false,
    };
    std::fs::write(
        dir.path().join("config.toml"),
        "cache = false\nretain_blobs = false\n",
    )
    .unwrap();
    node.reload_settings().unwrap();
    drop(retention);
    assert!(
        node.store.has(owner, &hash),
        "active input must survive until the final pin is released"
    );
    drop(pin);
    assert!(
        !node.store.has(owner, &hash),
        "job completion must obey the new retention setting"
    );
}

struct ServingFixture {
    _dir: tempfile::TempDir,
    node: Arc<Node>,
    requester: crate::farm::Identity,
    tls: crate::transport::TlsContext,
}

impl ServingFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let requester_dir = dir.path().join("a");
        let worker_dir = dir.path().join("b");
        let (requester, worker) =
            crate::node::tests::test_farm_identities(&requester_dir, "requester", "worker");
        let tls = crate::transport::TlsContext::new(&requester).unwrap();
        let node = crate::node::tests::make_test_node(&worker_dir, worker, 1);
        Self {
            _dir: dir,
            node,
            requester,
            tls,
        }
    }

    async fn connect(
        &self,
        job_id: JobId,
    ) -> (
        FramedConn<crate::transport::ClientStream>,
        tokio::task::JoinHandle<Option<()>>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let node = self.node.clone();
        let task = self.node.tasks.spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let crate::transport::Accepted::Peer {
                node_id, mut conn, ..
            } = crate::transport::accept(&node.tls, &node.id, tcp)
                .await
                .unwrap()
            else {
                panic!("expected authenticated peer");
            };
            assert_eq!(
                conn.recv().await.unwrap(),
                Some(Message::Reserve { job_id })
            );
            node.serve_job(node_id, Link::new(conn), job_id).await;
        });
        let (_, _, mut client) = crate::transport::connect(&self.tls, &self.requester, &addr)
            .await
            .unwrap();
        client.send(&Message::Reserve { job_id }).await.unwrap();
        assert!(matches!(
            client.recv().await.unwrap(),
            Some(Message::Reserved { .. })
        ));
        (client, task)
    }

    fn upload_spec(&self) -> JobSpec {
        let (mut spec, _) = spec_with(b"pending input");
        spec.cwd = ClientPath::parse(PathStyle::Posix, "/w").unwrap();
        spec.out_dir = ClientPath::parse(PathStyle::Posix, "/w/out").unwrap();
        spec.args = vec![
            crate::proto::Arg::Plain("--crate-name".into()),
            crate::proto::Arg::Plain("x".into()),
            crate::proto::Arg::Plain("--crate-type=lib".into()),
            crate::proto::Arg::Path(spec.inputs[0].path.clone()),
        ];
        spec
    }
}

// A valid request must be visible while inputs arrive, and retain its outcome.
#[tokio::test]
async fn served_activity_records_upload_and_disconnect() {
    let fixture = ServingFixture::new();
    let spec = fixture.upload_spec();
    let (mut client, task) = fixture.connect(spec.job_id).await;
    assert!(lock(&fixture.node.activity).snapshot().is_empty());
    client
        .send(&Message::JobRequest {
            spec,
            blob_key: [7; 32],
            repo_name: Some(" claude-code-mux ".into()),
        })
        .await
        .unwrap();
    let reply = client.recv().await.unwrap();
    assert!(
        matches!(reply, Some(Message::NeedBlobs { .. })),
        "{reply:?}"
    );
    let jobs = lock(&fixture.node.activity).snapshot();
    assert_eq!(jobs.len(), 1, "serving jobs must have retained metadata");
    assert_eq!(jobs[0].crate_name, "x");
    assert_eq!(jobs[0].repo_name.as_deref(), Some("claude-code-mux"));
    assert_eq!(jobs[0].state, JobState::Queued);
    assert_eq!(
        jobs[0].destination,
        Some(JobDestination::Serving(fixture.requester.node_id))
    );
    client.send(&Message::Cancel).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    let jobs = lock(&fixture.node.activity).snapshot();
    assert_eq!(jobs[0].repo_name.as_deref(), Some("claude-code-mux"));
    assert_eq!(jobs[0].state, JobState::Disconnected);
}

#[tokio::test]
async fn served_activity_finishes_on_shutdown_and_ignores_invalid_requests() {
    let fixture = ServingFixture::new();
    let mut spec = fixture.upload_spec();
    let (mut client, task) = fixture.connect(spec.job_id).await;
    spec.crate_name = "invalid\nname".into();
    client
        .send(&Message::JobRequest {
            spec,
            blob_key: [7; 32],
            repo_name: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        client.recv().await.unwrap(),
        Some(Message::Error { .. })
    ));
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    assert!(lock(&fixture.node.activity).snapshot().is_empty());

    let spec = fixture.upload_spec();
    let (mut client, task) = fixture.connect(spec.job_id).await;
    client
        .send(&Message::JobRequest {
            spec,
            blob_key: [7; 32],
            repo_name: Some("bad/path".into()),
        })
        .await
        .unwrap();
    assert!(matches!(
        client.recv().await.unwrap(),
        Some(Message::NeedBlobs { .. })
    ));
    tokio::time::timeout(Duration::from_secs(2), fixture.node.tasks.finish())
        .await
        .unwrap();
    assert!(task.await.unwrap().is_none());
    assert_eq!(lock(&fixture.node.activity).snapshot()[0].repo_name, None);
    assert_eq!(
        lock(&fixture.node.activity).snapshot()[0].state,
        JobState::Disconnected
    );
}

#[tokio::test]
async fn served_activity_and_compile_timing_retain_only_successful_results() {
    let mut fixture = ServingFixture::new();
    let active = crate::toolchain::query(std::path::Path::new("rustc")).unwrap();
    let toolchains = crate::toolchain::Toolchains::scan(&fixture.node.data_dir, false).unwrap();
    let installed = toolchains
        .list()
        .into_iter()
        .find(|t| t.id.same_compiler(&active))
        .unwrap();
    let node = Arc::get_mut(&mut fixture.node).unwrap();
    node.host_triple = installed.id.host.clone();
    node.toolchains = toolchains;

    for (source, expected) in [
        ("pub fn value() -> u32 { 42 }", JobState::Succeeded),
        ("compile_error!(\"fixture\");", JobState::Failed),
    ] {
        let mut spec = fixture.upload_spec();
        spec.toolchain = installed.id.clone();
        spec.target = installed.id.host.clone();
        spec.inputs[0].hash = BlobHash::of(source.as_bytes());
        spec.inputs[0].size = source.len() as u64;
        spec.args.extend([
            crate::proto::Arg::Plain("--emit=metadata".into()),
            crate::proto::Arg::Plain("--out-dir".into()),
            crate::proto::Arg::Path(spec.out_dir.clone()),
        ]);
        fixture
            .node
            .store
            .put(
                fixture.requester.node_id,
                &[7; 32],
                &spec.inputs[0].hash,
                source.as_bytes(),
            )
            .unwrap();
        let (mut client, task) = fixture.connect(spec.job_id).await;
        client
            .send(&Message::JobRequest {
                spec,
                blob_key: [7; 32],
                repo_name: None,
            })
            .await
            .unwrap();
        let mut started = false;
        let exit = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                match client.recv().await.unwrap().expect("executor reply") {
                    Message::Started => started = true,
                    Message::Exit { code } => break code,
                    Message::Error { message } => panic!("executor failed: {message}"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        assert!(started);
        assert_eq!(exit == 0, expected == JobState::Succeeded);
        drop(client); // Normal submitters close as soon as they receive Exit.
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        let jobs = lock(&fixture.node.activity).snapshot();
        assert_eq!(jobs[0].state, expected);
        assert!(jobs[0].elapsed_ms > 0);
    }
    let counters = fixture.node.counters_snapshot();
    let count = |key: &str| {
        counters
            .iter()
            .find(|(k, _)| k == key)
            .map_or(0, |(_, n)| *n)
    };
    assert_eq!(count("compile_serving_samples"), 1);
    assert_eq!(count("compile_serving_source.small.samples"), 1);
    assert_eq!(count("compile_serving_source.small.bytes"), 28);
    assert!(count("compile_serving_ms") > 0);
    assert_eq!(count("compile_local_samples"), 0);
    assert_eq!(count("compile_remote_samples"), 0);
    let jobs = lock(&fixture.node.activity).snapshot();
    assert_eq!(jobs.len(), 2);
    assert_ne!(jobs[0].job_id, jobs[1].job_id);
    assert_eq!(jobs[1].state, JobState::Succeeded);
}

#[tokio::test]
async fn serving_source_estimates_respect_client_paths_and_package_boundaries() {
    use crate::proto::{Arg, BlobHash, ClientPath, EnvValue, InputFile, PathStyle};
    for (style, package, sibling) in [
        (
            PathStyle::Windows,
            "C:/work/package",
            "C:/work/package-other",
        ),
        (PathStyle::Posix, "/work/package", "/work/package-other"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (id, _) = crate::node::tests::test_farm_identities(dir.path(), "size", "peer");
        let node = crate::node::tests::make_test_node(dir.path(), id, 1);
        let (mut spec, _) = spec_with(b"input");
        let path = |value: &str| ClientPath::parse(style, value).unwrap();
        spec.env = vec![("CARGO_MANIFEST_DIR".into(), EnvValue::Path(path(package)))];
        spec.args = vec![Arg::Path(path(&format!("{package}/src/lib.rs")))];
        spec.inputs = [
            (format!("{package}/src/lib.rs"), 64 << 10),
            (format!("{package}/src/target/module.rs"), 1024),
            (format!("{package}/target/generated.rs"), 1 << 20),
            (format!("{package}/.hidden.rs"), 1 << 20),
            (format!("{package}/src/.hidden/module.rs"), 1 << 20),
            (format!("{package}/README.md"), 1 << 20),
            (format!("{sibling}/src/lib.rs"), 1 << 20),
            (format!("{package}/libdependency.rlib"), 1 << 20),
        ]
        .into_iter()
        .map(|(name, size)| InputFile {
            path: path(&name),
            hash: BlobHash([0; 32]),
            size,
            executable: false,
        })
        .collect();
        node.record_serving_compile_timing(&spec, std::time::Duration::from_millis(40));
        let counters = node.counters_snapshot();
        let count = |key: &str| {
            counters
                .iter()
                .find(|(k, _)| k == key)
                .map_or(0, |(_, n)| *n)
        };
        assert_eq!(count("compile_serving_source.medium.samples"), 1);
        assert_eq!(
            count("compile_serving_source.medium.bytes"),
            (64 << 10) + 1024
        );
        // Without the manifest directory only the source argument's parent is known.
        spec.env.clear();
        node.record_serving_compile_timing(&spec, std::time::Duration::from_millis(40));
        let counters = node.counters_snapshot();
        assert!(counters.contains(&(
            "compile_serving_source.medium.bytes".into(),
            (128 << 10) + 1024
        )));
        spec.args.clear();
        node.record_serving_compile_timing(&spec, std::time::Duration::from_millis(10));
        let counters = node.counters_snapshot();
        assert!(counters.contains(&("compile_serving_samples".into(), 3)));
        assert!(counters.contains(&("compile_serving_ms".into(), 90)));
    }
}
