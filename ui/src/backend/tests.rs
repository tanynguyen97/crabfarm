use super::*;
use crabfarm::proto::{NodeId, Status};

#[test]
fn custom_home_never_reads_or_changes_default_startup() {
    let mut called = false;
    let result = with_startup_home(Some(std::ffi::OsStr::new("fixture-home")), || {
        called = true;
        Ok(true)
    });
    assert!(
        !called,
        "custom home accessed default startup configuration"
    );
    assert!(result.is_err());
}

#[test]
fn default_home_allows_startup_and_propagates_results() {
    for home in [None, Some(std::ffi::OsStr::new(""))] {
        assert!(with_startup_home(home, || Ok(true)).unwrap());
        assert!(
            with_startup_home(home, || Err::<(), _>(anyhow::anyhow!("fixture failure"))).is_err()
        );
    }
}

fn snapshot() -> Snapshot {
    Snapshot {
        in_farm: true,
        can_invite: true,
        running: true,
        autostart: None,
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
        jobs: Some(vec![]),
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
    let status = Status {
        node_id: peer_id,
        node_name: "peer".into(),
        host_triple: "x86_64-pc-windows-msvc".into(),
        slots_total: 8,
        slots_busy: 2,
        queue_len: 1,
        speed: 90,
        toolchains: vec![],
        targets: vec![],
        accepting: false,
    };

    let peer = snapshot.peer(&info, Some(&status));
    assert!(peer.online);
    assert!(!peer.accepting);
    assert!(peer.compatible);
    assert!(peer.failing);
    assert_eq!((peer.total, peer.busy), (8, 2));
}
