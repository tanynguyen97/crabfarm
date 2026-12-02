use super::*;

fn peer(id: u8, name: &str, addrs: &[&str], seen: u64) -> PeerInfo {
    PeerInfo {
        node_id: NodeId([id; 16]),
        node_name: name.into(),
        addrs: addrs.iter().map(|s| s.to_string()).collect(),
        last_seen: seen,
    }
}

/// CF-19: addresses that only make sense on the sender's own machine, or
/// that are not addresses of a host at all, are not taken from gossip.
#[test]
fn gossip_drops_loopback_unspecified_multicast_and_names() {
    for bad in [
        "127.0.0.1:47070",
        "127.8.9.1:1",
        "[::1]:47070",
        "0.0.0.0:47070",
        "[::]:47070",
        "224.0.0.251:5353",
        "[ff02::fb]:5353",
        "255.255.255.255:1",
        "10.0.0.2:0",
        // CF-25: link-local and cloud metadata addresses, also IPv4-mapped.
        "169.254.169.254:80",
        "169.254.1.1:47070",
        "[fe80::1]:47070",
        "[febf::1]:47070",
        "[::ffff:169.254.169.254]:80",
        "100.100.100.200:80",
        "192.0.0.192:80",
        "[fd00:ec2::254]:80",
        "evil.example:47070",
        "localhost:47070",
        "10.0.0.2",
        "",
    ] {
        assert!(!gossip_addr_ok(bad, false), "{bad}");
    }
    for ok in [
        "10.0.0.2:47070",
        "192.168.1.5:1",
        "[fd00::2]:47070",
        "100.64.0.1:47070",
        "169.255.0.1:47070",
        "[fec0::1]:47070",
        "[::ffff:10.0.0.2]:47070",
    ] {
        assert!(gossip_addr_ok(ok, false), "{ok}");
    }
    // Not even a local farm needs the metadata service.
    assert!(!gossip_addr_ok("169.254.169.254:80", true));
    // A farm on one machine keeps its loopback addresses, and nothing else changes.
    assert!(gossip_addr_ok("127.0.0.1:47070", true));
    assert!(!gossip_addr_ok("0.0.0.0:47070", true));
    assert!(is_loopback_peer("127.0.0.1:1"));
    assert!(is_loopback_peer("[::1]:1"));
    assert!(is_loopback_peer("LocalHost:1"));
    assert!(!is_loopback_peer("10.0.0.2:1"));
    assert!(!is_loopback_peer("desktop.tailnet:47070"));
    let got = sanitize_gossip(
        &[peer(
            2,
            "b",
            &["127.0.0.1:1", "10.0.0.2:47070", "0.0.0.0:1"],
            5,
        )],
        false,
    );
    assert_eq!(got[0].addrs, vec!["10.0.0.2:47070"]);
    assert_eq!(got[0].node_name, "b");
}

#[test]
fn merge_unions_addrs_keeps_max_seen_and_skips_self() {
    let me = NodeId([1; 16]);
    let mut book = PeerBook::default();
    assert!(book.merge(
        &[
            peer(2, "b", &["10.0.0.2:47070"], 100),
            peer(1, "me", &["10.0.0.1:47070"], 5)
        ],
        me
    ));
    assert_eq!(book.peers.len(), 1, "own id is never added");

    assert!(book.merge(
        &[peer(2, "b", &["10.0.0.2:47070", "b.tailnet:47070"], 50)],
        me
    ));
    let b = &book.peers[0];
    assert_eq!(b.addrs, vec!["10.0.0.2:47070", "b.tailnet:47070"]);
    assert_eq!(b.last_seen, 100, "older report does not lower last_seen");

    assert!(book.merge(&[peer(2, "b2", &[], 200)], me));
    assert_eq!(book.peers[0].last_seen, 200);
    assert_eq!(book.peers[0].node_name, "b2");

    assert!(
        !book.merge(&[peer(2, "b2", &["b.tailnet:47070"], 200)], me),
        "no change reports false"
    );
}

#[test]
fn merge_bounds_growth() {
    let me = NodeId([0; 16]);
    let mut book = PeerBook::default();
    let many: Vec<String> = (0..100).map(|i| format!("h{i}:1")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    book.merge(&[peer(2, "b", &refs, 1)], me);
    assert_eq!(book.peers[0].addrs.len(), MAX_ADDRS_PER_PEER);
    book.merge(&[peer(2, "b", &["extra:1"], 1)], me);
    assert_eq!(book.peers[0].addrs.len(), MAX_ADDRS_PER_PEER);
}

#[test]
fn book_round_trips_through_toml() {
    let dir = tempfile::tempdir().unwrap();
    assert!(PeerBook::load(dir.path()).unwrap().peers.is_empty());
    let mut book = PeerBook::default();
    book.merge(
        &[peer(2, "b", &["10.0.0.2:47070"], 100), peer(3, "c", &[], 0)],
        NodeId([1; 16]),
    );
    book.save(dir.path()).unwrap();
    let back = PeerBook::load(dir.path()).unwrap();
    assert_eq!(back.peers, book.peers);
    std::fs::write(dir.path().join("peers.toml"), "peers = 5").unwrap();
    assert!(PeerBook::load(dir.path()).is_err());
}

#[test]
fn candidates_dedupe_and_cap() {
    let mut c = CandidateSet::default();
    assert!(c.offer("aa", "10.0.0.1:1"));
    assert!(c.offer("aa", "10.0.0.1:1"));
    assert_eq!(c.len(), 1, "same (instance, addr) is one candidate");
    assert!(c.offer("aa", "10.0.0.2:1"));
    assert_eq!(c.len(), 2, "same instance, other addr is another candidate");
    // A flood of fake instances never grows the set past the cap.
    for i in 0..10_000 {
        c.offer(&format!("fake{i}"), "10.9.9.9:1");
        assert!(c.len() <= MAX_MDNS_CANDIDATES);
    }
    assert_eq!(c.len(), MAX_MDNS_CANDIDATES);
    // Verified members survive the flood; the flood replaces unverified ones.
    let mut c = CandidateSet::default();
    c.offer("real", "10.0.0.5:1");
    c.mark_verified("real", "10.0.0.5:1");
    for i in 0..1000 {
        c.offer(&format!("fake{i}"), "10.9.9.9:1");
    }
    assert_eq!(c.len(), MAX_MDNS_CANDIDATES);
    assert!(
        c.offer("real", "10.0.0.5:1") && c.len() == MAX_MDNS_CANDIDATES,
        "still known, not re-added"
    );
    // All verified and full: newcomers are dropped.
    let mut full = CandidateSet::default();
    for i in 0..MAX_MDNS_CANDIDATES {
        full.offer(&format!("n{i}"), "a:1");
        full.mark_verified(&format!("n{i}"), "a:1");
    }
    assert!(!full.offer("new", "a:1"));
    assert_eq!(full.len(), MAX_MDNS_CANDIDATES);
}

#[test]
fn connect_limiter_per_candidate_and_global() {
    let t0 = Instant::now();
    let mut l = ConnectLimiter::default();
    assert!(l.allow("a", "x:1", t0));
    assert!(
        !l.allow("a", "x:1", t0 + Duration::from_secs(29)),
        "same candidate within 30 s"
    );
    assert!(
        l.allow("a", "x:1", t0 + Duration::from_secs(30)),
        "after 30 s again"
    );
    // Global: four new candidates per second.
    let mut l = ConnectLimiter::default();
    let ok = (0..10)
        .filter(|i| l.allow(&format!("c{i}"), "x:1", t0))
        .count();
    assert_eq!(ok, MDNS_CONNECTS_PER_SEC);
    // A refused attempt does not burn the candidate's own slot.
    assert!(l.allow("c9", "x:1", t0 + Duration::from_secs(1)));
    // The per-candidate memory stays bounded.
    let mut l = ConnectLimiter::default();
    for i in 0..5000u64 {
        l.allow(&format!("z{i}"), "x:1", t0 + Duration::from_secs(40 * i));
    }
    assert!(l.last.len() <= 4 * MAX_MDNS_CANDIDATES + 1);
}

/// Needs working multicast on the machine; run by hand:
/// `cargo test mdns_smoke -- --ignored`.
#[tokio::test]
#[ignore = "needs multicast"]
async fn mdns_smoke() {
    let (tx_a, mut rx_a) = tokio::sync::mpsc::channel(MDNS_FOUND_QUEUE);
    let (tx_b, mut rx_b) = tokio::sync::mpsc::channel(MDNS_FOUND_QUEUE);
    let (tx_c, mut rx_c) = tokio::sync::mpsc::channel(MDNS_FOUND_QUEUE);
    let a = Mdns::start(
        NodeId([0xaa; 16]),
        "farm0000000000000000000000000001",
        41001,
        tx_a,
    )
    .unwrap();
    let b = Mdns::start(
        NodeId([0xbb; 16]),
        "farm0000000000000000000000000001",
        41002,
        tx_b,
    )
    .unwrap();
    // Same network, other farm: must be invisible to a and b.
    let c = Mdns::start(
        NodeId([0xcc; 16]),
        "farm0000000000000000000000000002",
        41003,
        tx_c,
    )
    .unwrap();
    let want = "bb".repeat(16);
    let got = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while let Some((id, addr)) = rx_a.recv().await {
            assert_ne!(id, "cc".repeat(16), "other farm leaked");
            if id == want && addr.ends_with(":41002") {
                return true;
            }
        }
        false
    })
    .await;
    assert!(got.unwrap_or(false), "node a never saw node b");
    let seen_b = rx_b.try_recv().map(|(id, _)| id);
    assert_ne!(seen_b, Ok("cc".repeat(16)));
    assert!(
        rx_c.try_recv()
            .map(|(id, _)| id == "aa".repeat(16) || id == "bb".repeat(16))
            != Ok(true)
    );
    a.stop();
    b.stop();
    c.stop();
}
