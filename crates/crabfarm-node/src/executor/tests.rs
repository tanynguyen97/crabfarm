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
        |_, _| Ok(()),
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
            got.push((*h, plain.to_vec()));
            Ok(())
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
