use super::*;
use crate::node::lock;
use crate::node::tests::{make_test_node, test_farm_identities};
use crate::{node::PeerState, proto::PeerInfo};

fn status(host: &str) -> Status {
    Status {
        node_id: NodeId([1; 16]),
        node_name: "fixture".into(),
        host_triple: host.into(),
        slots_total: 1,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![ToolchainId {
            release: "1.100.0".into(),
            commit_hash: "a".repeat(40),
            commit_date: "2026-11-01".into(),
            host: host.into(),
        }],
        targets: vec![vec![host.into()]],
        accepting: true,
    }
}

#[test]
fn directed_test_requires_matching_compiler_source_target_and_admission() {
    let local = status("x86_64-pc-windows-msvc");
    let mut remote = local.clone();
    assert!(common_toolchain(&local, &remote).is_ok());
    remote.toolchains[0].commit_hash = "b".repeat(40);
    assert_eq!(common_toolchain(&local, &remote), Err(Outcome::NoToolchain));
    remote = local.clone();
    remote.targets.clear();
    assert_eq!(common_toolchain(&local, &remote), Err(Outcome::NoToolchain));
    remote = local.clone();
    remote.accepting = false;
    assert_eq!(
        common_toolchain(&local, &remote),
        Err(Outcome::NotAccepting)
    );
    let mut mac = status("aarch64-apple-darwin");
    assert_eq!(common_toolchain(&local, &mac), Err(Outcome::NoToolchain));
    mac.targets[0].push(local.host_triple.clone());
    assert_eq!(
        common_toolchain(&local, &mac),
        Ok(local.toolchains[0].clone())
    );
    assert_eq!(common_toolchain(&mac, &local), Err(Outcome::NoToolchain));
}

#[test]
fn mac_diagnostic_fixture_uses_posix_paths_and_the_source_target() {
    let mac = status("aarch64-apple-darwin");
    let spec = fixture_spec(mac.toolchains[0].clone());
    assert_eq!(spec.cwd.style, PathStyle::Posix);
    assert_eq!(spec.target, mac.host_triple);
    assert!(spec.inputs[0].path.path.ends_with("/lib.rs"));
    assert!(
        !spec.needs_host,
        "the metadata fixture can run on a different host"
    );
}

#[tokio::test]
async fn directed_compiles_and_reverse_request_use_real_authenticated_executor() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_a = tmp.path().join("a");
    let dir_b = tmp.path().join("b");
    let (id_a, id_b) = test_farm_identities(&dir_a, "host", "worker");
    let mut a = make_test_node(&dir_a, id_a, 1);
    let mut b = make_test_node(&dir_b, id_b, 1);
    let host = crate::toolchain::query(std::path::Path::new("rustc"))
        .unwrap()
        .host;
    for node in [&mut a, &mut b] {
        let node = Arc::get_mut(node).unwrap();
        node.host_triple = host.clone();
        node.toolchains = crate::toolchain::Toolchains::scan(&node.data_dir, false).unwrap();
    }
    let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    for (source, destination, address) in [
        (&a, &b, listener_b.local_addr().unwrap()),
        (&b, &a, listener_a.local_addr().unwrap()),
    ] {
        let mut peer = PeerState::new(PeerInfo {
            node_id: destination.id.node_id,
            node_name: destination.id.node_name.clone(),
            addrs: vec![address.to_string()],
            last_seen: 0,
        });
        peer.conns = 1;
        peer.status = Some(destination.own_status());
        source.peers.insert_test_peer(peer);
    }
    let task_a = tokio::spawn(a.clone().peer_listener(listener_a));
    let task_b = tokio::spawn(b.clone().peer_listener(listener_b));
    a.discover_machine_role(b.id.node_id).await;
    b.discover_machine_role(a.id.node_id).await;
    assert_eq!(
        a.peers.test_peer(b.id.node_id).unwrap().farm_host,
        Some(false)
    );
    assert_eq!(
        b.peers.test_peer(a.id.node_id).unwrap().farm_host,
        Some(true)
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, a.test_machine_job(b.id.node_id))
            .await
            .unwrap(),
        Outcome::Passed
    );
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, a.reverse_machine_test(b.id.node_id))
            .await
            .unwrap(),
        Outcome::Passed
    );
    let served = lock(&a.activity).snapshot();
    assert!(
        served
            .iter()
            .any(|j| j.crate_name == "crabfarm_machine_test"
                && j.state == crate::proto::JobState::Succeeded)
    );
    let held = b.reserve_slot().unwrap();
    assert_eq!(
        a.test_machine_job(b.id.node_id).await,
        Outcome::BusyOrUnreachable
    );
    drop(held);
    assert_eq!(a.test_machine_job(NodeId([0; 16])).await, Outcome::Offline);
    for node in [&a, &b] {
        node.shutdown.cancel();
    }
    task_a.await.unwrap();
    task_b.await.unwrap();
}

#[tokio::test]
async fn zero_exit_without_verified_metadata_is_a_failed_test() {
    let tmp = tempfile::tempdir().unwrap();
    let (id, _) = test_farm_identities(&tmp.path().join("a"), "host", "peer");
    let node = make_test_node(&tmp.path().join("a"), id, 1);
    let (client, server) = tokio::io::duplex(4096);
    let mut link = Link::new(crate::transport::FramedConn::new(client));
    let fake = tokio::spawn(async move {
        let mut server = crate::transport::FramedConn::new(server);
        assert!(matches!(
            server.recv().await.unwrap(),
            Some(Message::DiagnosticJob { .. })
        ));
        server.send(&Message::Started).await.unwrap();
        server.send(&Message::Exit { code: 0 }).await.unwrap();
    });
    let spec = fixture_spec(status("x86_64-pc-windows-msvc").toolchains.remove(0));
    assert_eq!(
        node.drive_machine_job(&mut link, &spec).await.unwrap(),
        Outcome::Failed
    );
    fake.await.unwrap();
}

#[tokio::test]
async fn failed_dedicated_role_query_preserves_known_role() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_a = tmp.path().join("a");
    let (id_a, id_b) = test_farm_identities(&dir_a, "owner", "worker");
    let node = make_test_node(&dir_a, id_a, 1);
    let tls = crate::transport::TlsContext::new(&id_b).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut peer = crate::node::PeerState::new(crate::proto::PeerInfo {
        node_id: id_b.node_id,
        node_name: id_b.node_name.clone(),
        addrs: vec![listener.local_addr().unwrap().to_string()],
        last_seen: 0,
    });
    peer.conns = 1;
    peer.farm_host = Some(false);
    let peer_id = id_b.node_id;
    node.peers.insert_test_peer(peer);
    let responder = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let crate::transport::Accepted::Peer { mut conn, .. } =
            crate::transport::accept(&tls, &id_b, tcp).await.unwrap()
        else {
            panic!("expected authenticated peer");
        };
        assert!(matches!(
            conn.recv().await.unwrap(),
            Some(Message::QueryMachineInfo)
        ));
        // A failed optional request must not erase a previously valid role.
        conn.send(&Message::Error {
            message: "unsupported request".into(),
        })
        .await
        .unwrap();
    });
    node.discover_machine_role(peer_id).await;
    responder.await.unwrap();
    assert_eq!(
        node.peers.test_peer(peer_id).unwrap().farm_host,
        Some(false)
    );
}
