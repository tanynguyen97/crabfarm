//! Bounded cache queries over authenticated control connections.

use super::{Node, PeerRegistry};
use crate::proto::{Message, NodeId};
use std::sync::Arc;

/// Cache questions in flight to one peer, at most.
pub const CACHE_ASKS_PER_PEER: usize = 2;
/// Cache questions from peers answered at once; the rest are answered "miss".
pub(super) const CACHE_PROBES: usize = 16;

/// The body of [`Node::cache_ask`], on the peer table alone.
pub(super) async fn ask_over_control(
    peers: &PeerRegistry,
    peer: NodeId,
    key: [u8; 32],
    deadline: tokio::time::Instant,
) -> Option<Option<u64>> {
    let sem = peers.cache_semaphore(peer)?;
    // Declared before the channel: when this future ends for any reason
    // (answer, timeout, send failure, abort by its caller) the receiver is
    // dropped first and the guard then removes the dead waiter (R5).
    let _cleanup = WaiterCleanup {
        peers: peers.clone(),
        peer,
        key,
    };
    // Held until the answer (or the deadline): this is what bounds the
    // questions in flight to one peer.
    let _permit = tokio::time::timeout_at(deadline, sem.acquire_owned())
        .await
        .ok()?
        .ok()?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let ctrl = { peers.register_cache_waiter(peer, key, tx)? };
    ctrl.try_send(Message::CacheQuery { key }).ok()?;
    tokio::time::timeout_at(deadline, rx).await.ok()?.ok()
}

/// Removes the waiters of a question whose asker is gone, and the key's entry
/// when none is left, so unanswered questions cannot pile up in the peer table.
struct WaiterCleanup {
    peers: PeerRegistry,
    peer: NodeId,
    key: [u8; 32],
}

impl Drop for WaiterCleanup {
    fn drop(&mut self) {
        self.peers.clean_cache_waiters(self.peer, self.key);
    }
}

/// Hand a `CacheHave` (`Some`) or `CacheMiss` (`None`) from `peer` to the
/// questions waiting for `key`.
pub(super) fn answer_waiters(peers: &PeerRegistry, peer: NodeId, key: [u8; 32], have: Option<u64>) {
    peers.answer_cache_waiters(peer, key, have);
}

impl Node {
    /// Ask `peer` over its control connection whether it holds the cache
    /// entry for `key`. `Some(Some(bytes))` = it does, `Some(None)` = it does
    /// not, `None` = no answer in time or no control connection. At most
    /// [`CACHE_ASKS_PER_PEER`] questions are in flight to one peer; the others
    /// wait for a place until `deadline`. No new connection is made, so a
    /// burst of questions cannot take the peer's unauthenticated accept slots
    /// away from job connections.
    pub(crate) async fn cache_ask(
        self: &Arc<Self>,
        peer: NodeId,
        key: [u8; 32],
        deadline: tokio::time::Instant,
    ) -> Option<Option<u64>> {
        ask_over_control(&self.peers, peer, key, deadline).await
    }

    pub(super) fn cache_answered(&self, peer: NodeId, key: [u8; 32], have: Option<u64>) {
        answer_waiters(&self.peers, peer, key, have);
    }

    /// Answer a peer's `CacheQuery`: whether this node holds the entry. Any
    /// reason not to look (cache off, too many questions) is a miss.
    pub(super) fn answer_cache_query(
        self: &Arc<Self>,
        key: [u8; 32],
        reply: &tokio::sync::mpsc::Sender<Message>,
    ) {
        // No permit: nothing is spawned at all, the answer is a miss right
        // here (a burst of questions cannot make unbounded tasks, R5).
        let permit = if self.cache_enabled() {
            self.cache_probe_sem.clone().try_acquire_owned().ok()
        } else {
            None
        };
        let Some(permit) = permit else {
            let _ = reply.try_send(Message::CacheMiss { key });
            return;
        };
        let (node, reply) = (self.clone(), reply.clone());
        self.tasks.spawn(async move {
            let _permit = permit;
            let n = node.clone();
            let bytes = node
                .tasks
                .blocking(move || {
                    n.active_cache()?
                        .lookup(&crate::ccache::CacheKey(key))
                        .map(|e| e.total_bytes())
                })
                .await
                .ok()
                .flatten();
            let m = match bytes {
                Some(bytes) => Message::CacheHave { key, bytes },
                None => Message::CacheMiss { key },
            };
            // A full control channel drops the answer: the asker times out.
            let _ = reply.try_send(m);
        });
    }
}

#[cfg(test)]
mod tests;
