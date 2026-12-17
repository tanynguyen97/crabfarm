use super::*;

#[test]
fn debug_redacts_secrets_and_keeps_the_rest_readable() {
    let join = format!(
        "{:?}",
        Message::JoinRequest {
            token: [0xAB; 16],
            node_name: "beta".into(),
            public_key: vec![9; 32]
        }
    );
    assert!(!join.contains("171") && !join.contains("ab"), "{join}");
    assert!(join.contains("beta") && join.contains("redacted"));
    let ipc = format!(
        "{:?}",
        Message::IpcAuth {
            token: [200; 32],
            proto: PROTO_VERSION
        }
    );
    assert!(!ipc.contains("200"), "{ipc}");
    let mut key = [0u8; 32];
    key[0] = 77;
    key[31] = 88;
    let spec = JobSpec {
        job_id: JobId([1; 16]),
        toolchain: ToolchainId {
            release: "1.100.0".into(),
            commit_hash: "h".into(),
            commit_date: "d".into(),
            host: "x".into(),
        },
        target: "t".into(),
        args: vec![],
        cwd: ClientPath {
            style: PathStyle::Posix,
            path: "/".into(),
        },
        env: vec![("SECRET_VAR".into(), EnvValue::Plain("hunter2".into()))],
        inputs: vec![],
        dirs: vec![],
        out_dir: ClientPath {
            style: PathStyle::Posix,
            path: "/o".into(),
        },
        crate_name: "mycrate".into(),
        no_retain: false,
        needs_host: false,
        cache_paths: Vec::new(),
        shared_cache: false,
        link_profile: None,
        extra_env: vec![],
        build_env: vec![],
    };
    assert!(!format!("{spec:?}").contains("hunter2"));
    let job = format!(
        "{:?}",
        Message::JobRequest {
            spec,
            blob_key: key,
            repo_name: None,
        }
    );
    assert!(
        !job.contains("hunter2") && !job.contains("77") && !job.contains("88"),
        "{job}"
    );
    assert!(job.contains("mycrate") && job.contains("SECRET_VAR"));
    // Other variants stay readable.
    assert_eq!(
        format!("{:?}", Message::Exit { code: 3 }),
        "Exit { code: 3 }"
    );
    assert_eq!(format!("{:?}", Message::Started), "Started");
}

#[test]
fn peer_text_is_escaped_and_truncated() {
    assert_eq!(log_safe("a\nb\x1b[31m"), "a\\nb\\u{1b}[31m");
    let long = "x".repeat(500);
    let out = log_safe(&long);
    assert_eq!(out.len(), 203);
    assert!(out.ends_with("..."));
    let e = format!(
        "{:?}",
        Message::Error {
            message: format!("{long}\nFORGED")
        }
    );
    assert!(e.len() < 260 && !e.contains("FORGED"), "{e}");
}

#[test]
fn diagnostic_payloads_are_never_debug_logged() {
    for message in [
        Message::Stdout {
            line: "PRIVATE_SENTINEL".into(),
        },
        Message::Stderr {
            line: "PRIVATE_SENTINEL".into(),
        },
        Message::Error {
            message: "PRIVATE_SENTINEL".into(),
        },
    ] {
        assert!(!format!("{message:?}").contains("PRIVATE_SENTINEL"));
    }
    assert!(
        !format!(
            "{:?}",
            LocalCapture {
                lines: vec![(false, "PRIVATE_SENTINEL".into())]
            }
        )
        .contains("PRIVATE_SENTINEL")
    );
}
