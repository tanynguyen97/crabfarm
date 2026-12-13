use super::*;
use crate::node::tests::{make_test_node, test_farm_identities};
use crate::transport;

#[tokio::test]
async fn status_updates_recover_unknown_owner_role_after_addresses_arrive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_owner = tmp.path().join("owner");
    let dir_worker = tmp.path().join("worker");
    let (owner_id, worker_id) = test_farm_identities(&dir_owner, "legion-5-pro", "worker");
    let owner = make_test_node(&dir_owner, owner_id, 1);
    let worker = make_test_node(&dir_worker, worker_id, 1);
    assert_eq!(
        crabfarm_protocol::status::node_version(&worker.counters_snapshot(), None),
        Some(env!("CARGO_PKG_VERSION"))
    );
    let peer_id = owner.id.node_id;
    worker.peer_connected(peer_id, &owner.id.node_name, &owner.host_triple);
    // Initial discovery happens before gossip has supplied a usable address.
    worker.discover_machine_role(peer_id).await;
    assert!(worker.peers.test_peer(peer_id).unwrap().farm_host.is_none());
    assert!(
        worker
            .peers
            .test_peer(peer_id)
            .unwrap()
            .direct_failed_until
            .is_none()
    );
    // Existing job backoff must not prevent discovery when addresses arrive.
    let job_pause = Instant::now() + Duration::from_secs(300);
    worker.peers.test_set_direct_pause(peer_id, job_pause);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    worker
        .peers
        .test_set_addresses(peer_id, vec![listener.local_addr().unwrap().to_string()]);
    let server = owner.clone();
    let inbound = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let transport::Accepted::Peer { node_id, conn, .. } =
            transport::accept(&server.tls, &server.id, tcp)
                .await
                .unwrap()
        else {
            panic!("expected authenticated peer");
        };
        let mut link = Link::new(conn);
        let first = link.recv().await.unwrap();
        assert!(matches!(first, Message::QueryMachineInfo));
        server.serve_request(node_id, link, first).await.unwrap();
    });
    let (reply, mut requests) = tokio::sync::mpsc::channel(8);
    worker.on_control_message(peer_id, Message::StatusUpdate(owner.own_status()), &reply);
    let owner_key = format!("farm_host.{}", peer_id.to_hex());
    let discovered = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if worker.counters_snapshot().contains(&(owner_key.clone(), 1)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    if discovered.is_ok() {
        inbound.await.unwrap();
    } else {
        inbound.abort();
        let _ = inbound.await;
    }
    assert_eq!(
        worker.peers.test_peer(peer_id).unwrap().direct_failed_until,
        Some(job_pause)
    );
    worker.shutdown.cancel();
    owner.shutdown.cancel();
    assert!(
        discovered.is_ok(),
        "new status must recover the connected owner's role"
    );
    assert!(
        requests.try_recv().is_err(),
        "optional role requests must stay off control connections"
    );
}
