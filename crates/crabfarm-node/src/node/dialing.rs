//! Peer discovery dialing, backoff and dial-back handshakes.

use super::{DIALBACK_WAIT, FIRST_MESSAGE, JOB_IDLE, MAX_BACKOFF, Node, lock, unix_now};
use crate::discovery::CandidateSet;
use crate::link::Link;
use crate::proto::{Message, NodeId, PeerInfo};
use crate::transport;
use std::sync::{Arc, Mutex};
use std::time::Duration;

impl Node {
    // ------------------------------------------------------------ dialing

    pub(super) fn ensure_peer_dialer(self: &Arc<Self>, id: NodeId) {
        let key = format!("id:{}", id.to_hex());
        if !lock(&self.dialers).insert(key) {
            return;
        }
        let node = self.clone();
        self.tasks
            .spawn(async move { node.dial_peer_loop(id).await });
    }

    pub(super) fn ensure_addr_dialer(self: &Arc<Self>, addr: String) {
        if !lock(&self.dialers).insert(format!("addr:{addr}")) {
            return;
        }
        let node = self.clone();
        self.tasks
            .spawn(async move { node.dial_addr_loop(addr).await });
    }

    async fn sleep_or_shutdown(&self, d: Duration) -> bool {
        tokio::select! {
            _ = tokio::time::sleep(d) => false,
            _ = self.shutdown.cancelled() => true,
        }
    }

    async fn dial_peer_loop(self: Arc<Self>, id: NodeId) {
        let mut backoff = Duration::from_secs(1);
        loop {
            if self.shutdown.is_cancelled() {
                return;
            }
            if self.has_control(id) {
                backoff = Duration::from_secs(1);
                if self.sleep_or_shutdown(Duration::from_secs(5)).await {
                    return;
                }
                continue;
            }
            let addrs = lock(&self.peers)
                .get(&id)
                .map(|p| p.info.addrs.clone())
                .unwrap_or_default();
            let mut connected = false;
            for a in addrs {
                match transport::connect(&self.tls, &self.id, &a).await {
                    Ok((pid, hello, conn)) if pid == id => {
                        connected = true;
                        self.clone()
                            .run_control(pid, hello, Link::new(conn), None)
                            .await;
                        break;
                    }
                    Ok(_) => tracing::debug!("address {a} answered as a different node"),
                    Err(e) => tracing::debug!("dial {a}: {e:#}"),
                }
            }
            backoff = if connected {
                Duration::from_secs(1)
            } else {
                (backoff * 2).min(MAX_BACKOFF)
            };
            if self.sleep_or_shutdown(backoff).await {
                return;
            }
        }
    }

    /// Dial an address without knowing the node behind it (static `peers`).
    async fn dial_addr_loop(self: Arc<Self>, addr: String) {
        let mut backoff = Duration::from_secs(1);
        loop {
            if self.shutdown.is_cancelled() {
                return;
            }
            match transport::connect(&self.tls, &self.id, &addr).await {
                Ok((pid, hello, conn)) => {
                    let name = match &hello {
                        Message::Hello { node_name, .. } => node_name.clone(),
                        _ => String::new(),
                    };
                    self.learn_peers(&[PeerInfo {
                        node_id: pid,
                        node_name: name,
                        addrs: vec![addr.clone()],
                        last_seen: unix_now(),
                    }]);
                    if self.has_control(pid) {
                        // Already connected the other way round.
                        drop(conn);
                        if self.sleep_or_shutdown(Duration::from_secs(10)).await {
                            return;
                        }
                        continue;
                    }
                    backoff = Duration::from_secs(1);
                    self.clone()
                        .run_control(pid, hello, Link::new(conn), None)
                        .await;
                }
                Err(e) => {
                    tracing::debug!("dial {addr}: {e:#}");
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                }
            }
            if self.sleep_or_shutdown(backoff).await {
                return;
            }
        }
    }

    /// One connection attempt to an mDNS-learned candidate. A candidate that
    /// does not prove to be the farm member it announced is forgotten; a real
    /// member is handed to the normal per-node dial loop by `learn_peers`.
    pub(super) async fn try_mdns_candidate(
        self: Arc<Self>,
        instance: String,
        addr: String,
        cands: Arc<Mutex<CandidateSet>>,
    ) {
        match transport::connect(&self.tls, &self.id, &addr).await {
            Ok((pid, hello, conn)) => {
                if pid.to_hex() != instance {
                    tracing::debug!("mDNS candidate {addr} answered as a different node");
                    return;
                }
                lock(&cands).mark_verified(&instance, &addr);
                let name = match &hello {
                    Message::Hello { node_name, .. } => node_name.clone(),
                    _ => String::new(),
                };
                self.learn_peers(&[PeerInfo {
                    node_id: pid,
                    node_name: name,
                    addrs: vec![addr],
                    last_seen: unix_now(),
                }]);
                if self.has_control(pid) {
                    return;
                }
                self.clone()
                    .run_control(pid, hello, Link::new(conn), None)
                    .await;
            }
            Err(e) => tracing::debug!("mDNS candidate {addr}: {e:#}"),
        }
    }

    /// A connection that `peer` opened because this node asked for it: hand
    /// it to the waiting job. A token this node did not hand to exactly that
    /// peer (or one that expired) closes the connection.
    pub(super) fn dialed_in(&self, peer: NodeId, token: [u8; 16], link: Link) {
        // From here on it is this node's own job or cache connection, which
        // has no idle limit when this node opens it either.
        link.set_idle(None);
        let pending = {
            let mut d = lock(&self.dialbacks);
            match d.get(&token) {
                Some(p) if p.peer == peer => d.remove(&token),
                _ => None,
            }
        };
        match pending {
            Some(p) => {
                // A waiter that gave up drops the link, which closes it.
                let _ = p.tx.send(link);
            }
            None => tracing::debug!("dial-back connection with an unknown token closed"),
        }
    }

    /// `peer` cannot connect to this node: open the connection to it (CF-34).
    /// Only the peer's own known addresses are dialed; a peer asking for more
    /// concurrent handshakes than [`super::MAX_DIALBACKS`] is ignored and falls back
    /// on its side. The permit covers only the connect + `Dialed` handshake so
    /// running jobs are bounded by `cfg.slots` instead (CF-40).
    pub(super) fn dial_back(self: &Arc<Self>, peer: NodeId, token: [u8; 16]) {
        let peer_name = lock(&self.peers)
            .get(&peer)
            .map(|p| crate::proto::log_safe(&p.info.node_name))
            .unwrap_or_else(|| peer.to_hex());
        let Ok(permit) = self.dialback_sem.clone().try_acquire_owned() else {
            if let Some(suppressed) = self.dialback_refused_log.allow() {
                tracing::info!(
                    peer = peer_name.as_str(),
                    suppressed,
                    "dial-back request ignored: too many dial-back handshakes at once"
                );
            }
            return;
        };
        let node = self.clone();
        self.tasks.spawn(async move {
            let deadline = tokio::time::Instant::now() + DIALBACK_WAIT;
            let Some(mut race) = node.connect_peer(peer, deadline).await else {
                tracing::info!(
                    peer = peer_name.as_str(),
                    "dial-back failed: peer has no known addresses"
                );
                drop(permit);
                return;
            };
            let Some((_, conn)) = race.next().await else {
                tracing::info!(
                    peer = peer_name.as_str(),
                    "dial-back failed: no address answered within {}s",
                    DIALBACK_WAIT.as_secs()
                );
                drop(permit);
                return;
            };
            drop(race);
            let mut link = Link::new_with_idle(conn, Some(JOB_IDLE));
            if let Err(e) = link.send(Message::Dialed { token }).await {
                tracing::info!(
                    peer = peer_name.as_str(),
                    "dial-back failed: could not send Dialed: {e:#}"
                );
                drop(permit);
                return;
            }
            let first = match tokio::time::timeout(FIRST_MESSAGE, link.recv()).await {
                Ok(Some(m)) => m,
                Ok(None) => {
                    drop(permit);
                    return;
                }
                Err(_) => {
                    tracing::info!(
                        peer = peer_name.as_str(),
                        "dial-back failed: peer sent no request after Dialed"
                    );
                    drop(permit);
                    return;
                }
            };
            // Handshake + first request done: release before serving the job so
            // a 32-slot peer is not capped at MAX_DIALBACKS (16) concurrent jobs
            // while idle first-message waits stay bounded (CF-40).
            drop(permit);
            if let Err(e) = node.serve_request(peer, link, first).await {
                tracing::debug!("dial-back connection: {e:#}");
            }
        });
    }
}
