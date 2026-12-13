//! Golden wire fixtures established before extracting the protocol crate.
use crabfarm_protocol::proto::{
    ClientPath, JobId, LocalReason, Message, PROTO_VERSION, PathStyle, TimingStage,
};

#[test]
fn protocol_version_and_existing_frames_remain_compatible() {
    assert_eq!(PROTO_VERSION, 15);
    let fixtures = [
        (Message::QueryStatus, vec![22]),
        (
            Message::TrackLocalLibrary {
                job_id: JobId([2; 16]),
                crate_name: "x".into(),
                produces: vec![ClientPath::parse(PathStyle::Posix, "/x").unwrap()],
                externs: Vec::new(),
            },
            {
                let mut bytes = vec![49];
                bytes.extend_from_slice(&[2; 16]);
                bytes.extend_from_slice(&[1, b'x', 1, 1, 2, b'/', b'x', 0]);
                bytes
            },
        ),
        (Message::LocalArtifactChecked, vec![51]),
        (Message::RemoteBuildProbe { profile: 1 }, vec![53, 1]),
        (Message::RemoteBuildMissing { hashes: vec![] }, vec![59, 0]),
        (
            Message::LocalArtifact {
                path: ClientPath::parse(PathStyle::Posix, "/x").unwrap(),
            },
            vec![50, 1, 2, b'/', b'x'],
        ),
        (Message::ReloadSettings, vec![37]),
        (Message::SettingsReloaded, vec![38]),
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
        (Message::ResultAccepted, vec![46]),
        (Message::OutputPublished, vec![47]),
        (
            Message::Timing {
                stage: TimingStage::Compiler,
                elapsed_ms: 20,
            },
            vec![44, 1, 20],
        ),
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

// Audited protocol-7 observation schemas. Fixed bytes keep the read-only
// compatibility exception from surviving an unnoticed response shape change.
#[test]
fn protocol7_observation_responses_keep_their_wire_encoding() {
    use crabfarm_protocol::proto::{JobActivity, JobDestination, JobState, NodeId, Status};
    let status = Message::FarmStatus {
        local: Status {
            node_id: NodeId([1; 16]),
            node_name: "n".into(),
            host_triple: "h".into(),
            slots_total: 8,
            slots_busy: 2,
            queue_len: 1,
            speed: 100,
            toolchains: vec![],
            targets: vec![],
            accepting: true,
        },
        peers: vec![],
        counters: vec![("remote_ok".into(), 9)],
    };
    let mut status_bytes = vec![23];
    status_bytes.extend_from_slice(&[1; 16]);
    status_bytes.extend_from_slice(&[1, b'n', 1, b'h', 8, 2, 1, 100, 0, 0, 1, 0, 1, 9]);
    status_bytes.extend_from_slice(b"remote_ok");
    status_bytes.push(9);
    let activity = Message::RecentActivity {
        jobs: vec![JobActivity {
            job_id: JobId([2; 16]),
            crate_name: "x".into(),
            started_unix_ms: 1,
            elapsed_ms: 2,
            destination: Some(JobDestination::Local),
            state: JobState::Succeeded,
            local_reason: Some(LocalReason::NoPeer),
        }],
    };
    let mut activity_bytes = vec![35, 1];
    activity_bytes.extend_from_slice(&[2; 16]);
    activity_bytes.extend_from_slice(&[1, b'x', 1, 2, 1, 0, 2, 1, 1]);
    for (message, bytes) in [(status, status_bytes), (activity, activity_bytes)] {
        assert_eq!(postcard::to_stdvec(&message).unwrap(), bytes);
        assert_eq!(postcard::from_bytes::<Message>(&bytes).unwrap(), message);
    }
}

#[test]
fn activity_destinations_preserve_existing_tags_and_round_trip_serving() {
    use crabfarm_protocol::proto::{JobDestination, NodeId};
    for (destination, tag, peer) in [
        (JobDestination::Local, 0, None),
        (JobDestination::Remote(NodeId([4; 16])), 1, Some([4; 16])),
        (JobDestination::Cache, 2, None),
        (JobDestination::Serving(NodeId([5; 16])), 3, Some([5; 16])),
    ] {
        let mut bytes = vec![tag];
        if let Some(peer) = peer {
            bytes.extend_from_slice(&peer);
        }
        assert_eq!(postcard::to_stdvec(&destination).unwrap(), bytes);
        assert_eq!(
            postcard::from_bytes::<JobDestination>(&bytes).unwrap(),
            destination
        );
    }
}

#[test]
fn protocol15_job_spec_appends_the_link_environment_fingerprint() {
    use crabfarm_protocol::proto::{BlobHash, JobSpec, ToolchainId};
    let mut spec = JobSpec {
        job_id: JobId([1; 16]),
        toolchain: ToolchainId {
            release: "r".into(),
            commit_hash: "h".into(),
            commit_date: "d".into(),
            host: "t".into(),
        },
        target: "t".into(),
        args: vec![],
        cwd: ClientPath::parse(PathStyle::Posix, "/").unwrap(),
        env: vec![],
        extra_env: vec![],
        build_env: vec![],
        inputs: vec![],
        dirs: vec![],
        out_dir: ClientPath::parse(PathStyle::Posix, "/").unwrap(),
        crate_name: "x".into(),
        no_retain: true,
        needs_host: true,
        cache_paths: vec![],
        shared_cache: false,
        link_profile: None,
    };
    let mut old_shape = vec![1; 16];
    old_shape.extend_from_slice(&[
        1, b'r', 1, b'h', 1, b'd', 1, b't', 1, b't', 0, 1, 1, b'/', 0, 0, 0, 0, 0, 1, 1, b'/', 1,
        b'x', 1, 1, 0, 0,
    ]);
    assert!(
        postcard::from_bytes::<JobSpec>(&old_shape).is_err(),
        "old jobs cannot silently lose the profile binding"
    );
    assert_eq!(
        postcard::to_stdvec(&spec.legacy_wire().unwrap()).unwrap(),
        old_shape
    );
    let legacy: crabfarm_protocol::proto::LegacyJobSpec = postcard::from_bytes(&old_shape).unwrap();
    assert_eq!(JobSpec::from(legacy), spec);
    let mut no_profile = old_shape.clone();
    no_profile.push(0);
    assert_eq!(postcard::to_stdvec(&spec).unwrap(), no_profile);
    spec.link_profile = Some(BlobHash([3; 32]));
    assert!(
        spec.legacy_wire().is_none(),
        "link bindings must never be dropped"
    );
    let mut linked = old_shape;
    linked.push(1);
    linked.extend_from_slice(&[3; 32]);
    assert_eq!(postcard::to_stdvec(&spec).unwrap(), linked);
    assert_eq!(postcard::from_bytes::<JobSpec>(&linked).unwrap(), spec);
}
