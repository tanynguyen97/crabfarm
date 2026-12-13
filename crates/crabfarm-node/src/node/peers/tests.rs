use super::*;

#[test]
fn guards_release_only_their_own_peer_state() {
    let registry = PeerRegistry::default();
    let peer = NodeId([1; 16]);
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let first = registry.register(peer, "worker", "host", "1.2.3", tx.clone());
    let second = registry.register(peer, "worker", "host", "1.2.3", tx);
    let reservation = registry.reserve(peer).unwrap();
    {
        let mut peers = lock(&registry.0);
        let p = peers.get_mut(&peer).unwrap();
        p.reach = Reach::Failing;
        p.unreachable_until = Some(Instant::now() - Duration::from_secs(1));
    }
    let mut probes = registry.probes_due(Instant::now());
    assert_eq!(probes.len(), 1);
    assert!(registry.probes_due(Instant::now()).is_empty());
    drop(first);
    {
        let peers = lock(&registry.0);
        let p = &peers[&peer];
        assert_eq!(p.conns, 1);
        assert_eq!(p.ctrl.len(), 1);
        assert_eq!(p.pending, 1);
        assert!(p.probing);
    }
    drop(reservation);
    drop(probes.pop());
    {
        let peers = lock(&registry.0);
        let p = &peers[&peer];
        assert_eq!(p.pending, 0);
        assert!(!p.probing);
    }
    drop(second);
    let peers = lock(&registry.0);
    let p = &peers[&peer];
    assert_eq!(p.conns, 0);
    assert!(p.ctrl.is_empty());
}

#[test]
fn version_is_kept_offline_and_refreshed_on_reconnect() {
    let registry = PeerRegistry::default();
    let peer = NodeId([1; 16]);
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let version = || {
        let mut counters = vec![];
        registry.append_status_counters(&mut counters);
        crabfarm_protocol::status::node_version(&counters, Some(peer)).map(str::to_owned)
    };
    let first = registry.register(peer, "worker", "host", "1.2.3", tx.clone());
    assert_eq!(version().as_deref(), Some("1.2.3"));
    drop(first);
    assert_eq!(version().as_deref(), Some("1.2.3"));
    let second = registry.register(peer, "worker", "host", "1.2.4-rc.1", tx);
    assert_eq!(version().as_deref(), Some("1.2.4-rc.1"));
    drop(second);
}
