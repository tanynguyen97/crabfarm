use super::*;
use crate::proto::{NodeId, Status};

fn sample_spec() -> EsbuildTaskSpec {
    EsbuildTaskSpec {
        job_id: JobId([1; 16]),
        version: "0.25.12".into(),
        loader: JsLoader::Ts,
        target: JsTarget::Es(2022),
        sourcefile: "index.ts".into(),
        inline_sourcemap: false,
        source_hash: BlobHash::of(b"const x: number = 1;"),
        source_size: 20,
        timeout_secs: 60,
    }
}

#[test]
fn validate_esbuild_spec_rejects_bad_paths_sizes_targets_and_timeouts() {
    assert!(validate_esbuild_spec(&sample_spec()).is_ok());

    for bad_name in ["", ".", "..", "a/b.ts", r"a\b.ts", "C:a.ts", "a\0b.ts"] {
        let mut s = sample_spec();
        s.sourcefile = bad_name.into();
        assert!(validate_esbuild_spec(&s).is_err(), "{bad_name:?}");
    }

    let mut oversized = sample_spec();
    oversized.source_size = MAX_ESBUILD_SOURCE_BYTES as u64 + 1;
    assert!(validate_esbuild_spec(&oversized).is_err());

    let mut bad_target = sample_spec();
    bad_target.target = JsTarget::Es(2014);
    assert!(validate_esbuild_spec(&bad_target).is_err());

    for bad_timeout in [0, MAX_ESBUILD_TIMEOUT_SECS + 1] {
        let mut s = sample_spec();
        s.timeout_secs = bad_timeout;
        assert!(validate_esbuild_spec(&s).is_err(), "{bad_timeout}");
    }

    let mut bad_version = sample_spec();
    bad_version.version = "0.25.12 --plugin".into();
    assert!(validate_esbuild_spec(&bad_version).is_err());
}

#[test]
fn load_verified_esbuild_tools_skips_invalid_entries() {
    let tools = load_verified_esbuild_tools(&[
        EsbuildToolConfig {
            path: std::path::PathBuf::from("relative/esbuild"),
            version: "0.25.12".into(),
            blake3: "0".repeat(64),
        },
        EsbuildToolConfig {
            path: std::path::PathBuf::from(if cfg!(windows) {
                r"C:\nonexistent\esbuild.exe"
            } else {
                "/nonexistent/esbuild"
            }),
            version: "0.25.12".into(),
            blake3: "not-hex".into(),
        },
    ]);
    assert!(tools.is_empty());
}

#[test]
fn esbuild_candidates_require_proto_20_matching_version_and_prefer_free_slots() {
    let registry = crate::node::peers::PeerRegistry::default();
    let now = Instant::now();
    let tool = EsbuildToolId {
        version: "0.25.12".into(),
        blake3: [1; 32],
    };

    let old_peer = NodeId([1; 16]);
    let busy_peer = NodeId([2; 16]);
    let free_peer = NodeId([3; 16]);
    let wrong_ver = NodeId([4; 16]);

    for (id, name, proto, busy, total, ver) in [
        (old_peer, "old", 19, 0, 4, "0.25.12"),
        (busy_peer, "busy", 20, 4, 4, "0.25.12"),
        (free_peer, "free", 20, 1, 4, "0.25.12"),
        (wrong_ver, "wrong", 20, 0, 4, "0.24.0"),
    ] {
        registry.peer_connected(id, name, "x86_64-pc-windows-msvc", "1.2.5", None);
        registry.set_proto(id, proto);
        registry.set_esbuild_tools(
            id,
            vec![EsbuildToolId {
                version: ver.into(),
                blake3: tool.blake3,
            }],
        );
        registry.update_status(
            id,
            Status {
                node_id: id,
                node_name: name.into(),
                host_triple: "x86_64-pc-windows-msvc".into(),
                slots_total: total,
                slots_busy: busy,
                queue_len: 0,
                speed: 100,
                toolchains: vec![],
                targets: vec![],
                accepting: true,
            },
        );
    }

    assert!(!registry.begin_esbuild_query(old_peer, now, Duration::from_secs(30)));
    assert!(registry.begin_esbuild_query(free_peer, now, Duration::from_secs(30)));
    assert_eq!(
        registry.esbuild_candidates("0.25.12", now),
        vec![free_peer, busy_peer]
    );
}

#[tokio::test]
async fn blob_chunk_round_trip_handles_empty_and_rejects_mismatch() {
    let (a, b) = tokio::io::duplex(64 * 1024);
    let sender = Link::new(crate::transport::FramedConn::new(a));
    let mut receiver = Link::new(crate::transport::FramedConn::new(b));

    // Empty payload sends no frames and verifies empty hash.
    send_blob_chunks(&sender, BlobHash::of(&[]), &[])
        .await
        .unwrap();
    let empty = recv_blob_chunks(&mut receiver, BlobHash::of(&[]), 0, 1024)
        .await
        .unwrap();
    assert!(empty.is_empty());

    // Non-empty payload round-trips and matches hash.
    let payload = b"export const answer = 42;\n".repeat(100);
    let hash = BlobHash::of(&payload);
    let send_task = tokio::spawn({
        let payload = payload.clone();
        async move {
            send_blob_chunks(&sender, hash, &payload).await.unwrap();
            sender.close().await;
        }
    });
    let received = recv_blob_chunks(&mut receiver, hash, payload.len() as u64, 1024 * 1024)
        .await
        .unwrap();
    send_task.await.unwrap();
    assert_eq!(received, payload);

    // Mismatched empty hash is rejected.
    assert!(
        recv_blob_chunks(&mut receiver, BlobHash([9; 32]), 0, 1024)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn worker_refuses_unconfigured_esbuild_version_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let (id_a, _) = crate::node::tests::test_farm_identities(dir.path(), "a", "b");
    let node = crate::node::tests::make_test_node(dir.path(), id_a, 2);
    let (a, b) = tokio::io::duplex(64 * 1024);
    let client = Link::new(crate::transport::FramedConn::new(a));
    let mut server = Link::new(crate::transport::FramedConn::new(b));
    let spec = sample_spec();
    let job_id = spec.job_id;
    let err = node
        .serve_esbuild(NodeId([9; 16]), &mut server, job_id, spec, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not configured"), "{err}");
    drop(client);
}

#[tokio::test]
async fn remote_esbuild_executes_real_binary_and_matches_local_output() {
    let Ok(bin) = std::env::var("CRABFARM_ESBUILD_BIN") else {
        return;
    };
    let bin = std::path::PathBuf::from(bin);
    let identity = esbuild::identify(&bin).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (id_a, id_b) = crate::node::tests::test_farm_identities(dir.path(), "worker", "submitter");
    let worker = crate::node::tests::make_test_node(dir.path(), id_a, 2);
    *worker.esbuild_tools.write().unwrap() = load_verified_esbuild_tools(&[EsbuildToolConfig {
        path: bin.clone(),
        version: identity.version.clone(),
        blake3: identity.blake3.clone(),
    }]);
    assert_eq!(worker.advertised_esbuild_tools().len(), 1);

    let tool = TrustedTool::new(&bin, &identity.version, &identity.blake3).unwrap();
    let source = b"export const greet = (name: string): string => `hi ${name}`;\n".to_vec();
    let local = esbuild::transform_bytes(
        &tool,
        BytesTransform {
            source: source.clone(),
            sourcefile: "greet.ts",
            loader: Loader::Ts,
            target: Target::Es(2022),
            inline_sourcemap: true,
        },
        &Limits::default(),
        None,
    )
    .unwrap();
    let BytesOutcome::Published {
        output: local_output,
        ..
    } = local
    else {
        panic!("expected local publish");
    };

    let (a, b) = tokio::io::duplex(256 * 1024);
    let mut client = Link::new(crate::transport::FramedConn::new(a));
    let mut server = Link::new(crate::transport::FramedConn::new(b));
    let spec = EsbuildTaskSpec {
        job_id: JobId([7; 16]),
        version: identity.version.clone(),
        loader: JsLoader::Ts,
        target: JsTarget::Es(2022),
        sourcefile: "greet.ts".into(),
        inline_sourcemap: true,
        source_hash: BlobHash::of(&source),
        source_size: source.len() as u64,
        timeout_secs: 30,
    };
    let worker_task = tokio::spawn({
        let worker = worker.clone();
        let spec = spec.clone();
        async move {
            worker
                .serve_esbuild(id_b.node_id, &mut server, spec.job_id, spec, None)
                .await
                .unwrap();
            server.close().await;
        }
    });
    send_blob_chunks(&client, spec.source_hash, &source)
        .await
        .unwrap();
    let outcome = loop {
        match client.recv().await.unwrap() {
            Message::Started | Message::Keepalive | Message::Stderr { .. } => continue,
            Message::EsbuildResult { outcome, .. } => break outcome,
            other => panic!("unexpected frame: {other:?}"),
        }
    };
    let EsbuildOutcome::Ok {
        output_hash,
        output_size,
    } = outcome
    else {
        panic!("expected Ok outcome");
    };
    let remote_output = recv_blob_chunks(
        &mut client,
        output_hash,
        output_size,
        MAX_ESBUILD_OUTPUT_BYTES,
    )
    .await
    .unwrap();
    assert_eq!(client.recv().await, Some(Message::Exit { code: 0 }));
    worker_task.await.unwrap();
    assert_eq!(remote_output, local_output);

    // Genuine tool failure returns ToolFailed with diagnostics.
    let bad = b"export const broken = (;\n".to_vec();
    let (a, b) = tokio::io::duplex(256 * 1024);
    let mut client = Link::new(crate::transport::FramedConn::new(a));
    let mut server = Link::new(crate::transport::FramedConn::new(b));
    let bad_spec = EsbuildTaskSpec {
        job_id: JobId([8; 16]),
        source_hash: BlobHash::of(&bad),
        source_size: bad.len() as u64,
        ..spec
    };
    let worker_task = tokio::spawn({
        let worker = worker.clone();
        let spec = bad_spec.clone();
        async move {
            worker
                .serve_esbuild(id_b.node_id, &mut server, spec.job_id, spec, None)
                .await
                .unwrap();
            server.close().await;
        }
    });
    send_blob_chunks(&client, bad_spec.source_hash, &bad)
        .await
        .unwrap();
    let mut stderr = String::new();
    let failed = loop {
        match client.recv().await.unwrap() {
            Message::Started | Message::Keepalive => continue,
            Message::Stderr { line } => {
                stderr.push_str(&line);
                stderr.push('\n');
            }
            Message::EsbuildResult { outcome, .. } => break outcome,
            other => panic!("unexpected frame: {other:?}"),
        }
    };
    assert!(matches!(
        failed,
        EsbuildOutcome::ToolFailed { code: Some(1) }
    ));
    assert!(!stderr.trim().is_empty());
    assert_eq!(client.recv().await, Some(Message::Exit { code: 1 }));
    worker_task.await.unwrap();
}
