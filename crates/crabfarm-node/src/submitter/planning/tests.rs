use super::*;
use crate::proto::{ClientPath, JobId, PathStyle};

/// CF-44 (M2): `unknown_dep.*` counters must only increment when a job
/// actually falls back with `LocalReason::UnknownDependency`, never when
/// `plan()` returns `NoPeer` or `LocalSlotFree`.
#[tokio::test]
async fn unknown_dep_counters_only_increment_on_unknown_dependency_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("node");
    let id = crate::farm::create(&dir, "sub").unwrap();
    let node = crate::node::tests::make_test_node(&dir, id, 4);
    let tc = crate::proto::ToolchainId {
        release: "1.99.0".into(),
        commit_hash: "0".repeat(40),
        commit_date: "2026-10-13".into(),
        host: "x86_64-pc-windows-msvc".into(),
    };
    let spec = JobSpec {
        job_id: JobId([9; 16]),
        toolchain: tc.clone(),
        target: "x86_64-pc-windows-msvc".into(),
        crate_name: "demo".into(),
        args: Vec::new(),
        env: Vec::new(),
        extra_env: Vec::new(),
        build_env: Vec::new(),
        cwd: posix("/p"),
        out_dir: posix("/p/target/deps"),
        inputs: Vec::new(),
        dirs: Vec::new(),
        no_retain: false,
        needs_host: false,
        cache_paths: Vec::new(),
        shared_cache: false,
        link_profile: None,
    };
    let info = SubmitInfo {
        produces: Vec::new(),
        outputs: Vec::new(),
        externs: Vec::new(),
        input: posix("/p/src/lib.rs"),
        search_dirs: Vec::new(),
        link_libs: Vec::new(),
    };
    let dep = posix("/p/target/deps/libfoo-1.rlib");

    // 1. No online peer: plan returns NoPeer and leaves unknown_dep.* at 0.
    let r = node
        .plan(
            spec.clone(),
            &info,
            Some(Err(PrepError::UnknownDep(
                crate::depgraph::Unknown::NotRecorded(dep.clone()),
            ))),
            crate::config::ProcMacroPolicy::Sandbox,
        )
        .await;
    assert!(matches!(r, Err(LocalReason::NoPeer)));
    let snap = node.counters_snapshot();
    assert!(!snap.iter().any(|(k, _)| k.starts_with("unknown_dep.")));

    // 2. Add an online eligible peer with free slots: plan now consumes the
    // prepared UnknownDep and increments unknown_dep.changed.
    let peer_id = NodeId([0xaa; 16]);
    {
        let mut st = crate::node::PeerState::new_for_test(peer_id, "worker");
        st.conns = 1;
        st.status = Some(crate::proto::Status {
            node_id: peer_id,
            node_name: "worker".into(),
            host_triple: "x86_64-pc-windows-msvc".into(),
            slots_total: 8,
            slots_busy: 0,
            queue_len: 0,
            speed: 100,
            toolchains: vec![tc],
            targets: vec![vec!["x86_64-pc-windows-msvc".into()]],
            accepting: true,
        });
        lock(&node.peers).insert(peer_id, st);
    }
    let r2 = node
        .plan(
            spec,
            &info,
            Some(Err(PrepError::UnknownDep(
                crate::depgraph::Unknown::Changed(dep),
            ))),
            crate::config::ProcMacroPolicy::Sandbox,
        )
        .await;
    assert!(matches!(r2, Err(LocalReason::UnknownDependency)));
    let changed = node
        .counters_snapshot()
        .into_iter()
        .find(|(k, _)| k == "unknown_dep.changed")
        .map(|(_, v)| v)
        .unwrap_or(0);
    assert_eq!(changed, 1);
}

fn posix(s: &str) -> ClientPath {
    ClientPath::parse(PathStyle::Posix, s).unwrap()
}
