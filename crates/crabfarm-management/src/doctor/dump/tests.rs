use super::super::{NodeView, tests::st};
use super::*;
use crate::proto::NodeId;

#[test]
fn tail_log_handles_missing_small_and_large_files() {
    let d = tempfile::tempdir().unwrap();
    let missing = tail_log(&d.path().join("nope.log"), 50, 1024);
    assert!(!missing.exists);
    assert!(missing.lines.is_empty());

    let log = d.path().join("node.log");
    std::fs::write(&log, "line1\nline2\nline3\nline4\n").unwrap();
    let small = tail_log(&log, 2, 1024);
    assert!(small.exists);
    assert!(!small.truncated_by_bytes);
    assert_eq!(small.lines, vec!["line3", "line4"]);

    // Large file exceeding byte cap: seeks from tail and drops the partial leading line.
    let mut big = String::new();
    for i in 0..200 {
        big.push_str(&format!("entry-{i:04}-payload-0123456789\n"));
    }
    std::fs::write(&log, &big).unwrap();
    let capped = tail_log(&log, 500, 512);
    assert!(capped.truncated_by_bytes);
    assert_eq!(
        capped.lines.last().unwrap(),
        "entry-0199-payload-0123456789"
    );
    assert!(
        capped.lines.first().unwrap().starts_with("entry-"),
        "partial leading line should be dropped: {:?}",
        capped.lines.first()
    );

    // Single line longer than the byte cap is still preserved instead of yielding empty.
    std::fs::write(&log, "x".repeat(1024)).unwrap();
    let one_long = tail_log(&log, 10, 256);
    assert!(one_long.truncated_by_bytes);
    assert_eq!(one_long.lines.len(), 1);
    assert_eq!(one_long.lines[0].len(), 256);
}

#[test]
fn diagnostic_dump_includes_toolchains_config_log_and_excludes_secrets() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("farm")).unwrap();
    std::fs::create_dir_all(d.path().join("logs")).unwrap();
    // Plant recognizable secret values in every secret file that --dump must NEVER read.
    std::fs::write(d.path().join("farm/ca.key"), "SECRET_CA_KEY_VALUE").unwrap();
    std::fs::write(d.path().join("node.key"), "SECRET_NODE_KEY_VALUE").unwrap();
    std::fs::write(d.path().join("blob.key"), "SECRET_BLOB_KEY_VALUE").unwrap();
    std::fs::write(d.path().join("cache.key"), "SECRET_CACHE_KEY_VALUE").unwrap();
    std::fs::write(d.path().join("ipc.token"), "SECRET_IPC_TOKEN_VALUE").unwrap();
    std::fs::write(d.path().join("farm/invites.toml"), "SECRET_INVITE_TOKEN").unwrap();
    std::fs::write(d.path().join("farm/ca.crt"), b"dummy-ca-cert-der").unwrap();
    std::fs::write(d.path().join("node.id"), "0123456789abcdef0123456789abcdef").unwrap();
    std::fs::write(
        d.path().join("config.toml"),
        "prefer_remote = true\nlocal_slots = 4\nforward_env = [\"MY_SAFE_VAR\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.path().join("env_forward.toml"),
        "my_crate = [\"UNFORWARDED_VAR\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.path().join("logs/node.log"),
        "2026-11-23 INFO node started\n2026-11-23 INFO job fell back\n",
    )
    .unwrap();

    let mut dump = gather_dump(d.path(), 50).unwrap();
    // Inject a live NodeView with mismatched toolchains to verify compatibility reporting.
    let mut local_st = st("FOCALOR");
    local_st.toolchains = vec![crate::proto::ToolchainId {
        release: "1.100.0".into(),
        commit_hash: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        commit_date: "2026-11-09".into(),
        host: "x86_64-pc-windows-msvc".into(),
    }];
    local_st.targets = vec![vec!["x86_64-pc-windows-msvc".into()]];

    let mut peer_st = st("DESKTOP-PC");
    peer_st.toolchains = vec![crate::proto::ToolchainId {
        release: "1.99.0".into(),
        commit_hash: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        commit_date: "2026-10-01".into(),
        host: "x86_64-pc-windows-msvc".into(),
    }];
    peer_st.targets = vec![vec!["x86_64-pc-windows-msvc".into()]];

    dump.facts.node = Some(NodeView {
        local: local_st,
        peers: vec![(
            PeerInfo {
                node_id: NodeId([2; 16]),
                node_name: "DESKTOP-PC".into(),
                addrs: vec!["192.168.1.20:47070".into()],
                last_seen: 1000,
            },
            Some(peer_st),
        )],
        counters: vec![("local.NoPeer".into(), 7), ("remote_ok".into(), 0)],
    });

    let text = render_dump(&dump);
    assert!(text.contains("=== crabfarm diagnostic dump"), "{text}");
    assert!(text.contains("prefer_remote = true"), "{text}");
    assert!(text.contains("MY_SAFE_VAR"), "{text}");
    assert!(text.contains("UNFORWARDED_VAR"), "{text}");
    assert!(text.contains("0 of 1 local toolchain(s) match"), "{text}");
    assert!(text.contains("local.NoPeer = 7"), "{text}");
    assert!(text.contains("INFO job fell back"), "{text}");
    for forbidden in [
        "SECRET_CA_KEY_VALUE",
        "SECRET_NODE_KEY_VALUE",
        "SECRET_BLOB_KEY_VALUE",
        "SECRET_CACHE_KEY_VALUE",
        "SECRET_IPC_TOKEN_VALUE",
        "SECRET_INVITE_TOKEN",
    ] {
        assert!(!text.contains(forbidden), "dump leaked secret {forbidden}!");
    }
}
