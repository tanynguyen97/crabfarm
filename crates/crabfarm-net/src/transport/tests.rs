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
