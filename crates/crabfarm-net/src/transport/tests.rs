use super::*;
use crate::proto::{BlobHash, JobSpec, LegacyJobSpec};

fn legacy_spec_bytes() -> Vec<u8> {
    let mut bytes = vec![1; 16];
    bytes.extend_from_slice(&[
        1, b'r', 1, b'h', 1, b'd', 1, b't', 1, b't', 0, 1, 1, b'/', 0, 0, 0, 0, 0, 1, 1, b'/', 1,
        b'x', 1, 1, 0, 0,
    ]);
    bytes
}

#[test]
fn audited_jobs_use_the_exact_legacy_layout_in_both_directions() {
    for protocol in 12..15 {
        for tag in [9, 48] {
            let bytes = legacy_spec_bytes();
            let legacy: LegacyJobSpec = postcard::from_bytes(&bytes).unwrap();
            let spec = JobSpec::from(legacy);
            let message = if tag == 9 {
                Message::JobRequest {
                    spec,
                    blob_key: [7; 32],
                    repo_name: None,
                }
            } else {
                Message::DiagnosticJob {
                    spec,
                    blob_key: [7; 32],
                }
            };
            let mut expected = vec![tag];
            expected.extend_from_slice(&bytes);
            expected.extend_from_slice(&[7; 32]);
            assert_eq!(encode_peer_frame(&message, protocol).unwrap(), expected);
            assert_eq!(decode_peer_frame(&expected, protocol).unwrap(), message);
            expected.push(0);
            assert!(decode_peer_frame(&expected, protocol).is_err());
            assert!(decode_peer_frame(&expected[..expected.len() - 2], protocol).is_err());
            let mut linked = message;
            match &mut linked {
                Message::JobRequest { spec, .. } | Message::DiagnosticJob { spec, .. } => {
                    spec.link_profile = Some(BlobHash([9; 32]));
                }
                _ => unreachable!(),
            }
            assert!(encode_peer_frame(&linked, protocol).is_err());
            let current = encode_peer_frame(&linked, PROTO_VERSION).unwrap();
            assert_eq!(decode_peer_frame(&current, PROTO_VERSION).unwrap(), linked);
        }
    }
}

#[test]
fn only_protocol_18_carries_the_build_repository() {
    let spec = JobSpec::from(postcard::from_bytes::<LegacyJobSpec>(&legacy_spec_bytes()).unwrap());
    let blob_key = [7; 32];
    let legacy = Message::JobRequest {
        spec: spec.clone(),
        blob_key,
        repo_name: None,
    };
    let named = Message::JobRequest {
        spec: spec.clone(),
        blob_key,
        repo_name: Some("crabfarm".into()),
    };
    for protocol in 12..18 {
        let bytes = encode_peer_frame(&named, protocol).unwrap();
        if protocol >= 15 {
            assert_eq!(bytes, postcard::to_stdvec(&(9u8, &spec, blob_key)).unwrap());
        }
        assert_eq!(decode_peer_frame(&bytes, protocol).unwrap(), legacy);
    }
    let bytes = encode_peer_frame(&named, 18).unwrap();
    assert_eq!(decode_peer_frame(&bytes, 18).unwrap(), named);
}

#[test]
fn esbuild_frames_are_refused_for_peers_below_protocol_20() {
    use crate::proto::{EsbuildOutcome, EsbuildTaskSpec, JobId, JsLoader, JsTarget};
    let spec = EsbuildTaskSpec {
        job_id: JobId([1; 16]),
        version: "0.25.12".into(),
        loader: JsLoader::Js,
        target: JsTarget::Esnext,
        sourcefile: "index.js".into(),
        inline_sourcemap: false,
        source_hash: BlobHash([2; 32]),
        source_size: 10,
        timeout_secs: 30,
    };
    for message in [
        Message::QueryEsbuildTools,
        Message::EsbuildTools { tools: vec![] },
        Message::EsbuildRequest {
            spec,
            repo_name: None,
        },
        Message::EsbuildResult {
            outcome: EsbuildOutcome::ToolFailed { code: Some(1) },
            worker_blake3: [3; 32],
        },
    ] {
        for protocol in 12..20 {
            assert!(
                encode_peer_frame(&message, protocol).is_err(),
                "protocol {protocol} must not receive {message:?}"
            );
        }
        let encoded = encode_peer_frame(&message, 20).unwrap();
        assert_eq!(decode_peer_frame(&encoded, 20).unwrap(), message);
    }
}

#[test]
fn only_exact_audited_rejections_trigger_downgrade() {
    for protocol in 0..=16 {
        let text = format!("peer speaks protocol 15, this node speaks {protocol}");
        assert_eq!(
            legacy_rejection(&text, 15),
            (12..15).contains(&protocol).then_some(protocol)
        );
        assert_eq!(legacy_rejection(&(text + " extra"), 15), None);
    }
    assert_eq!(
        legacy_rejection("peer speaks protocol 14, this node speaks 12", 15),
        None
    );
}

#[tokio::test]
async fn split_links_retain_the_negotiated_job_codec() {
    let (a, b) = tokio::io::duplex(4096);
    let mut raw = FramedConn::new(b);
    let mut link = crate::link::Link::new(FramedConn::with_protocol(a, 12));
    let mut body = vec![9];
    body.extend_from_slice(&legacy_spec_bytes());
    body.extend_from_slice(&[7; 32]);
    raw.stream
        .write_all(&(body.len() as u32).to_le_bytes())
        .await
        .unwrap();
    raw.stream.write_all(&body).await.unwrap();
    let message = tokio::time::timeout(Duration::from_secs(2), link.rx.recv())
        .await
        .unwrap()
        .unwrap();
    link.tx.send(message).await.unwrap();
    assert_eq!(raw.recv_raw(MAX_FRAME).await.unwrap().unwrap(), body);
    link.close().await;
}

#[tokio::test]
async fn oversized_peer_frames_are_rejected() {
    let (mut a, b) = tokio::io::duplex(64);
    let mut receiver = FramedConn::new(b);
    a.write_all(&((MAX_FRAME + 1) as u32).to_le_bytes())
        .await
        .unwrap();
    assert!(receiver.recv().await.is_err());

    let (a, _) = tokio::io::duplex(64);
    let mut sender = FramedConn::new(a);
    let artifact = Message::RemoteBuildBinary {
        hash: BlobHash([0; 32]),
        contents: vec![0; MAX_FRAME],
    };
    assert!(
        sender
            .send(&artifact)
            .await
            .unwrap_err()
            .to_string()
            .contains("exceeds")
    );
}
