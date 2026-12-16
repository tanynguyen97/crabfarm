use super::*;
use crabfarm::proto::{NodeId, Status};

#[test]
fn process_only_home_never_changes_sign_in_startup() {
    let mut called = false;
    let result = with_startup_home(false, || {
        called = true;
        Ok(true)
    });
    assert!(
        !called,
        "process-only home accessed sign-in startup configuration"
    );
    assert!(result.is_err());
}

#[test]
fn covered_home_allows_startup_and_propagates_results() {
    assert!(with_startup_home(true, || Ok(true)).unwrap());
    assert!(with_startup_home(true, || Err::<(), _>(anyhow::anyhow!("fixture failure"))).is_err());
}

fn snapshot() -> Snapshot {
    Snapshot {
        repositories: vec![],
        in_farm: true,
        can_invite: true,
        invite_addresses: vec![],
        running: true,
        autostart: Err(crate::backend::StartupUnavailable::DataHome),
        local: Some(Status {
            node_id: NodeId([1; 16]),
            node_name: "local".into(),
            host_triple: "x86_64-pc-windows-msvc".into(),
            slots_total: 4,
            slots_busy: 1,
            queue_len: 0,
            speed: 100,
            toolchains: vec![],
            targets: vec![],
            accepting: true,
        }),
        peers: vec![],
        counters: vec![("jobs.completed".into(), 7)],
        jobs: Some(Default::default()),
        settings: Default::default(),
        cache_path: std::path::absolute("fixture-cache").unwrap(),
    }
}

#[test]
fn counter_returns_value_and_zero_for_unknown_name() {
    let snapshot = snapshot();
    assert_eq!(snapshot.counter("jobs.completed"), 7);
    assert_eq!(snapshot.counter("jobs.failed"), 0);
}

#[test]
fn peer_maps_status_and_reachability_counter() {
    let mut snapshot = snapshot();
    let peer_id = NodeId([2; 16]);
    let info = proto::PeerInfo {
        node_id: peer_id,
        node_name: "peer".into(),
        addrs: vec![],
        last_seen: 0,
    };
    snapshot
        .counters
        .push((format!("reach.{}", peer_id.to_hex()), 3));
    let local = snapshot.local.as_mut().unwrap();
    let compiler = proto::ToolchainId {
        release: "1.100.0".into(),
        commit_hash: "a".repeat(40),
        commit_date: "2026-11-09".into(),
        host: local.host_triple.clone(),
    };
    local.toolchains = vec![compiler.clone()];
    local.targets = vec![vec![local.host_triple.clone()]];
    let mac_host = "aarch64-apple-darwin".to_string();
    let status = Status {
        node_id: peer_id,
        node_name: "peer".into(),
        host_triple: mac_host.clone(),
        slots_total: 8,
        slots_busy: 2,
        queue_len: 1,
        speed: 90,
        targets: vec![vec![compiler.host.clone(), mac_host.clone()]],
        toolchains: vec![proto::ToolchainId {
            host: mac_host,
            ..compiler
        }],
        accepting: false,
    };

    let peer = snapshot.peer(&info, Some(&status));
    assert!(peer.online);
    assert!(!peer.accepting);
    assert!(peer.counted_in_capacity_estimate);
    assert!(peer.failing);
    assert_eq!((peer.total, peer.busy), (8, 2));
}
