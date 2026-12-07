//! Authenticated peer control sessions and gossip.

use super::{
    CONTROL_SILENCE, Node, PeerState, STATUS_BUSY, STATUS_IDLE, lock, reachable_addrs, unix_now,
};
use crate::link::Link;
use crate::proto::{Message, NodeId, PeerInfo};
use std::sync::Arc;
use std::time::{Duration, Instant};

impl Node {
    // -------------------------------------------------------------- peers

    fn gossip_list(&self) -> Vec<PeerInfo> {
        let mut v: Vec<PeerInfo> = lock(&self.peers).values().map(|p| p.info.clone()).collect();
        v.push(PeerInfo {
            node_id: self.id.node_id,
            node_name: self.id.node_name.clone(),
            addrs: reachable_addrs(self.listen_addr),
            last_seen: unix_now(),
        });
        v
    }

    /// Merge learned peers into the table and the persisted book, and start
    /// dialing the ones with addresses.
    pub fn learn_peers(self: &Arc<Self>, incoming: &[PeerInfo]) {
        let mut changed = false;
        {
            let mut book = lock(&self.book);
            if book.merge(incoming, self.id.node_id) {
                changed = true;
                if let Err(e) = book.save(&self.data_dir) {
                    tracing::warn!("could not save peers.toml: {e:#}");
                }
            }
        }
        let mut to_dial = Vec::new();
        {
            let book = lock(&self.book);
            let mut peers = lock(&self.peers);
            for p in &book.peers {
                if p.node_id == self.id.node_id {
                    continue;
                }
                let e = peers
                    .entry(p.node_id)
                    .or_insert_with(|| PeerState::new(p.clone()));
                if e.info.addrs != p.addrs {
                    e.info.addrs = p.addrs.clone();
                }
                if p.last_seen > e.info.last_seen {
                    e.info.last_seen = p.last_seen;
                    e.info.node_name = p.node_name.clone();
                }
                if !p.addrs.is_empty() {
                    to_dial.push(p.node_id);
                }
            }
        }
        let _ = changed;
        for id in to_dial {
            self.ensure_peer_dialer(id);
        }
    }

    pub(super) fn has_control(&self, id: NodeId) -> bool {
        lock(&self.peers).get(&id).is_some_and(|p| p.conns > 0)
    }

    #[cfg(test)]
    pub(super) fn peer_connected(&self, id: NodeId, name: &str, host: &str) {
        self.peer_registry().peer_connected(id, name, host, None);
    }
    #[cfg(test)]
    pub(super) fn peer_disconnected(&self, id: NodeId) {
        self.peer_registry().peer_disconnected(id, None);
    }

    /// Serve one control connection (either direction) until it ends.
    /// `first` is a message already read from an inbound connection.
    pub(super) async fn run_control(
        self: Arc<Self>,
        peer: NodeId,
        hello: Message,
        mut link: Link,
        first: Option<Message>,
    ) {
        let Message::Hello {
            node_name,
            host_triple,
            ..
        } = &hello
        else {
            return;
        };
        let _control = self
            .peer_registry()
            .register(peer, node_name, host_triple, link.tx.clone());
        self.start_machine_role_discovery(peer);
        if let Err(e) = self.control_loop(peer, &mut link, first).await {
            tracing::debug!("control connection ended: {e:#}");
        }
    }

    async fn push_status(&self, link: &Link) -> anyhow::Result<()> {
        link.send(Message::StatusUpdate(self.own_status())).await
    }

    async fn control_loop(
        self: &Arc<Self>,
        peer: NodeId,
        link: &mut Link,
        first: Option<Message>,
    ) -> anyhow::Result<()> {
        link.send(Message::PeerList {
            peers: self.gossip_list(),
        })
        .await?;
        self.push_status(link).await?;
        let reply = link.tx.clone();
        if let Some(m) = first {
            self.on_control_message(peer, m, &reply);
        }
        let mut status_rx = self.status_tx.subscribe();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut last_push = Instant::now();
        let mut last_rx = Instant::now();
        loop {
            tokio::select! {
                m = link.recv() => {
                    let Some(m) = m else { return Ok(()) };
                    last_rx = Instant::now();
                    self.on_control_message(peer, m, &reply);
                }
                _ = tick.tick() => {
                    if last_rx.elapsed() > CONTROL_SILENCE {
                        anyhow::bail!("peer silent for {}s", CONTROL_SILENCE.as_secs());
                    }
                    let period = if self.is_busy() { STATUS_BUSY } else { STATUS_IDLE };
                    if last_push.elapsed() >= period {
                        self.push_status(link).await?;
                        last_push = Instant::now();
                    }
                }
                _ = status_rx.changed() => {
                    self.push_status(link).await?;
                    last_push = Instant::now();
                }
                _ = self.shutdown.cancelled() => return Ok(()),
            }
        }
    }

    fn on_control_message(
        self: &Arc<Self>,
        peer: NodeId,
        m: Message,
        reply: &tokio::sync::mpsc::Sender<Message>,
    ) {
        match m {
            Message::CacheQuery { key } => self.answer_cache_query(key, reply),
            Message::DialBack { token } => self.dial_back(peer, token),
            Message::CacheHave { key, bytes } => self.cache_answered(peer, key, Some(bytes)),
            Message::CacheMiss { key } => self.cache_answered(peer, key, None),
            Message::PeerList { peers } => {
                // Addresses from the network: only ones another machine can use (CF-19).
                let peers = crate::discovery::sanitize_gossip(&peers, self.allow_loopback_gossip);
                self.learn_peers(&peers)
            }
            Message::StatusUpdate(s) => {
                // A member may only report for itself.
                if s.node_id != peer {
                    tracing::debug!("status for a different node ignored");
                    return;
                }
                let mut peers = lock(&self.peers);
                if let Some(e) = peers.get_mut(&peer) {
                    e.info.last_seen = unix_now();
                    e.status = Some(s);
                }
                drop(peers);
                self.start_machine_role_discovery(peer);
            }
            _ => tracing::debug!("unexpected message on a control connection ignored"),
        }
    }
}

#[cfg(test)]
mod tests;
