use super::*;

#[test]
fn guards_release_only_their_own_peer_state() {
    let registry = PeerRegistry::default();
    let peer = NodeId([1; 16]);
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let first = registry.register(peer, "worker", "host", tx.clone());
    let second = registry.register(peer, "worker", "host", tx);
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
