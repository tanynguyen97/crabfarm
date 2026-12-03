//! Golden wire fixtures established before extracting the protocol crate.
use crabfarm_protocol::proto::{ClientPath, JobId, LocalReason, Message, PROTO_VERSION, PathStyle};

#[test]
fn protocol_version_and_existing_frames_remain_compatible() {
    assert_eq!(PROTO_VERSION, 8);
    let fixtures = [
        (Message::QueryStatus, vec![22]),
        (Message::Keepalive, vec![26]),
        (Message::Shutdown, vec![27]),
        (Message::QueryActivity, vec![34]),
        (Message::RecentActivity { jobs: vec![] }, vec![35, 0]),
        (
            Message::QueueLocal {
                job_id: JobId([1; 16]),
                crate_name: "x".into(),
                reason: LocalReason::Incremental,
            },
            {
                let mut bytes = vec![36];
                bytes.extend_from_slice(&[1; 16]);
                bytes.extend_from_slice(&[1, b'x']);
                bytes.push(11);
                bytes
            },
        ),
        (Message::Exit { code: -1 }, vec![16, 1]),
        (
            Message::Reserve {
                job_id: JobId([1; 16]),
            },
            {
                let mut bytes = vec![6];
                bytes.extend_from_slice(&[1; 16]);
                bytes
            },
        ),
        (
            Message::IpcAuth {
                token: [2; 32],
                proto: 7,
            },
            {
                let mut bytes = vec![18];
                bytes.extend_from_slice(&[2; 32]);
                bytes.push(7);
                bytes
            },
        ),
    ];
    for (message, expected) in fixtures {
        assert_eq!(postcard::to_stdvec(&message).unwrap(), expected);
        assert_eq!(postcard::from_bytes::<Message>(&expected).unwrap(), message);
    }
}

#[test]
fn client_path_methods_and_encoding_remain_compatible() {
    let path = ClientPath::parse(PathStyle::Posix, "/src/lib.rs").unwrap();
    let mut expected = vec![1, 11];
    expected.extend_from_slice(b"/src/lib.rs");
    assert_eq!(postcard::to_stdvec(&path).unwrap(), expected);
    assert_eq!(postcard::from_bytes::<ClientPath>(&expected).unwrap(), path);
}

#[test]
fn local_reason_encodings_are_append_only() {
    for (index, reason) in [
        LocalReason::NotEligible,
        LocalReason::NoPeer,
        LocalReason::PeersBusy,
        LocalReason::UnknownDependency,
        LocalReason::TooLarge,
        LocalReason::LocalOnlyPath,
        LocalReason::RemoteFailed,
        LocalReason::RemoteCompileErrorRetry,
        LocalReason::EnvDependency,
        LocalReason::LocalSlotFree,
        LocalReason::SandboxPathInOutput,
        LocalReason::Incremental,
        LocalReason::TestHarness,
        LocalReason::Linking,
        LocalReason::NonRustcDriver,
        LocalReason::NativeCpu,
        LocalReason::CustomTarget,
        LocalReason::UnsupportedInvocation,
    ]
    .into_iter()
    .enumerate()
    {
        let bytes = vec![index as u8];
        assert_eq!(postcard::to_stdvec(&reason).unwrap(), bytes);
        assert_eq!(postcard::from_bytes::<LocalReason>(&bytes).unwrap(), reason);
    }
}
