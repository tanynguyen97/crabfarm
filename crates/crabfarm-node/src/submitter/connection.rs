//! Authenticated peer connections, reservation and reachability recovery.

use super::{Liveness, compile_timing::accumulate};
use crate::link::Link;
use crate::node::{DIALBACK_WAIT, Node, PendingDial, Reach, lock};
use crate::proto::{JobId, Message, NodeId};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RESERVE_WAIT: Duration = Duration::from_secs(10);
/// Everything up to "slot reserved" (connect, handshake, reserve) for one job,
/// over all addresses and both targets (CF-27).
pub(super) const OPEN_DEADLINE: Duration = Duration::from_secs(12);

/// The address that worked last time gets this head start over the others.
const ADDR_HEAD_START: Duration = Duration::from_millis(300);
/// Direct connects get at most this long when a dial-back can follow (CF-34).
const DIRECT_BUDGET: Duration = Duration::from_secs(4);
/// After no address of a peer answered, dial-backs come first for this long.
const DIRECT_RETRY_AFTER: Duration = Duration::from_secs(300);
/// A peer that could not be reached either way gets no jobs for this long.
pub(crate) const UNREACHABLE_PAUSE: Duration = Duration::from_secs(60);

/// The answer to `Reserve` on a fresh job connection.
enum Reservation {
    Ok(Link),
    Busy,
    Failed,
}

/// Removes a dial-back this node waits on when the waiter ends (answered,
/// timed out or cancelled), so tokens cannot pile up.
struct DialCleanup<'a> {
    node: &'a Node,
    token: [u8; 16],
}

impl Drop for DialCleanup<'_> {
    fn drop(&mut self) {
        lock(&self.node.dialbacks).remove(&self.token);
    }
}

/// Connects to several addresses at once and hands out the successes in the
/// order they finish. Dropping it cancels the connects that are still running.
pub(crate) struct Race<T> {
    set: tokio::task::JoinSet<Option<(String, T)>>,
    deadline: tokio::time::Instant,
}

impl<T: 'static> Race<T> {
    /// The next success, or `None` when all failed or the deadline passed.
    pub(crate) async fn next(&mut self) -> Option<(String, T)> {
        loop {
            match tokio::time::timeout_at(self.deadline, self.set.join_next()).await {
                Ok(Some(Ok(Some(found)))) => return Some(found),
                Ok(Some(_)) => continue,
                Ok(None) | Err(_) => return None,
            }
        }
    }
}

/// Start `connect(addr)` for every address; the first address starts at once,
/// the rest after `others_delay`.
fn race_first<T, F, Fut>(
    addrs: Vec<String>,
    deadline: tokio::time::Instant,
    others_delay: Duration,
    connect: F,
) -> Race<T>
where
    T: Send + 'static,
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Option<T>> + Send + 'static,
{
    let mut set = tokio::task::JoinSet::new();
    for (i, a) in addrs.into_iter().enumerate() {
        let fut = connect(a.clone());
        let delay = if i == 0 { Duration::ZERO } else { others_delay };
        set.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            fut.await.map(|t| (a, t))
        });
    }
    Race { set, deadline }
}

/// Outcome of asking a peer to dial back (CF-40): keeps local queue saturation
/// distinct from real network/peer failures so a healthy peer is never marked
/// `Failing` because local jobs queued for a handshake slot.
pub(crate) enum DialBackOutcome {
    Connected(Link),
    QueueTimeout,
    Failed,
}

/// Clears `PeerState::probing` when `probe_peer` exits for any reason.
struct ProbeGuard {
    node: Arc<Node>,
    peer: NodeId,
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        if let Some(p) = lock(&self.node.peers).get_mut(&self.peer) {
            p.probing = false;
        }
    }
}

/// Pure transition rule for [`Node::note_job_connect_failed`] (CF-40):
/// an untried or already-failing peer marks `Failing` on the first failure,
/// while an already-working peer (`Direct` or `DialBack`) absorbs one
/// transient failure before being paused.
pub(crate) fn record_connect_failure(reach: Reach, failures: &mut u32) -> bool {
    *failures = failures.saturating_add(1);
    matches!(reach, Reach::Untried | Reach::Failing) || *failures >= 2
}

impl Node {
    /// Connect to `peer`: its addresses are tried at the same time and the
    /// first one that answers wins (CF-27): one dead address must not cost
    /// seconds per target. The winner is remembered and goes first next time.
    pub(crate) async fn connect_peer(
        self: &Arc<Self>,
        peer: NodeId,
        deadline: tokio::time::Instant,
    ) -> Option<Race<crate::transport::FramedConn<crate::transport::ClientStream>>> {
        let (mut addrs, good, peer_name) = {
            let peers = lock(&self.peers);
            let p = peers.get(&peer)?;
            (
                p.info.addrs.clone(),
                p.good_addr.clone(),
                crate::proto::log_safe(&p.info.node_name),
            )
        };
        // The address that worked last time starts first; the others join
        // after a short head start, so a healthy peer sees one connection.
        let mut head_start = false;
        if let Some(g) = good
            && let Some(i) = addrs.iter().position(|a| *a == g)
        {
            addrs.swap(0, i);
            head_start = true;
        }
        let me = self.clone();
        Some(race_first(
            addrs,
            deadline,
            if head_start {
                ADDR_HEAD_START
            } else {
                Duration::ZERO
            },
            move |a: String| {
                let me = me.clone();
                let peer_name = peer_name.clone();
                async move {
                    let (pid, _hello, conn) =
                        match crate::transport::connect(&me.tls, &me.id, &a).await {
                            Ok(c) => c,
                            Err(e) => {
                                tracing::info!(
                                    peer = peer_name.as_str(),
                                    "link to a peer address failed: {e:#}"
                                );
                                return None;
                            }
                        };
                    if pid != peer {
                        tracing::info!(
                            peer = peer_name.as_str(),
                            "link reached another node than the one asked for"
                        );
                        return None;
                    }
                    Some(conn)
                }
            },
        ))
    }

    /// Whether a direct connection to `peer` is worth trying now, and whether
    /// a dial-back can follow (a live control connection exists).
    pub(super) fn direct_and_dial_back(&self, peer: NodeId) -> Option<(bool, bool)> {
        let now = Instant::now();
        let peers = lock(&self.peers);
        let p = peers.get(&peer)?;
        Some((
            p.direct_failed_until.is_none_or(|t| t <= now),
            !p.ctrl.is_empty(),
        ))
    }

    /// The deadline for direct attempts: with a dial-back still possible they
    /// get part of the time only, so the dial-back has time too.
    pub(super) fn direct_deadline(
        deadline: tokio::time::Instant,
        can_dial_back: bool,
    ) -> tokio::time::Instant {
        if !can_dial_back {
            return deadline;
        }
        let now = tokio::time::Instant::now();
        let half = deadline.saturating_duration_since(now) / 2;
        deadline.min(now + DIRECT_BUDGET.min(half))
    }

    /// Remember how `peer` was (or was not) reached (CF-34, CF-40).
    pub(super) fn note_reach(&self, peer: NodeId, reach: Reach) {
        let now = Instant::now();
        let mut peers = lock(&self.peers);
        let Some(p) = peers.get_mut(&peer) else {
            return;
        };
        if p.reach != reach {
            tracing::info!(
                peer = crate::proto::log_safe(&p.info.node_name).as_str(),
                "job connections: {reach:?}"
            );
        }
        p.set_reach(reach, now);
    }

    /// Record a failed job connection attempt (direct and dial-back both
    /// failed). A peer that was already working (`Direct` or `DialBack`) takes
    /// two consecutive failures before being marked `Failing` for
    /// [`UNREACHABLE_PAUSE`], so one transient blip does not disable a busy
    /// farm peer (CF-40).
    pub(super) fn note_job_connect_failed(&self, peer: NodeId) {
        let (should_fail, peer_name, failures) = {
            let mut peers = lock(&self.peers);
            let Some(p) = peers.get_mut(&peer) else {
                return;
            };
            let fail = p.connect_failed(Instant::now());
            (
                fail,
                crate::proto::log_safe(&p.info.node_name),
                p.reach_failures,
            )
        };
        if should_fail {
            tracing::info!(peer = peer_name.as_str(), "job connections: Failing");
        } else {
            tracing::info!(
                peer = peer_name.as_str(),
                failures,
                "job connection attempt failed; keeping peer active for retry"
            );
        }
    }

    pub(super) fn note_direct_failed(&self, peer: NodeId) {
        if let Some(p) = lock(&self.peers).get_mut(&peer) {
            p.direct_failed_until = Some(Instant::now() + DIRECT_RETRY_AFTER);
        }
    }

    /// Ask `peer` over its control connection to open a connection to this
    /// node (CF-34) and wait for it until `deadline`. Concurrent outgoing
    /// dial-back handshakes are bounded below `MAX_UNAUTHENTICATED` (per-peer
    /// permit acquired before the global permit so one busy peer cannot starve
    /// another), and a local queue wait timeout returns
    /// [`DialBackOutcome::QueueTimeout`] without blaming the peer (CF-40).
    pub(crate) async fn dial_back_link(
        self: &Arc<Self>,
        peer: NodeId,
        deadline: tokio::time::Instant,
    ) -> DialBackOutcome {
        self.dial_back_link_inner(peer, deadline, true).await
    }

    pub(super) async fn dial_back_link_inner(
        self: &Arc<Self>,
        peer: NodeId,
        deadline: tokio::time::Instant,
        count_stat: bool,
    ) -> DialBackOutcome {
        let Some((ctrl, peer_sem, peer_name)) = ({
            let peers = lock(&self.peers);
            peers.get(&peer).and_then(|p| {
                let name = crate::proto::log_safe(&p.info.node_name);
                let Some((_, ctrl)) = p.ctrl.first() else {
                    tracing::info!(
                        peer = name.as_str(),
                        "dial-back failed: no live control connection"
                    );
                    return None;
                };
                Some((ctrl.clone(), p.dial_back_sem.clone(), name))
            })
        }) else {
            return DialBackOutcome::Failed;
        };
        // Reserve half the remaining budget (up to DIALBACK_WAIT) for the
        // actual network handshake so queueing cannot starve it and blame a
        // healthy peer.
        let now = tokio::time::Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        let handshake_reserve = DIALBACK_WAIT.min(remaining / 2);
        let queue_deadline = deadline
            .checked_sub(handshake_reserve)
            .unwrap_or(now)
            .max(now);
        // Take the per-peer permit BEFORE the global permit so waiters for one
        // busy peer never hold global permits and starve another peer.
        let Ok(Ok(_peer_permit)) =
            tokio::time::timeout_at(queue_deadline, peer_sem.acquire_owned()).await
        else {
            tracing::info!(
                peer = peer_name.as_str(),
                "dial-back queued too long: per-peer concurrency slot busy"
            );
            return DialBackOutcome::QueueTimeout;
        };
        let Ok(Ok(_total_permit)) = tokio::time::timeout_at(
            queue_deadline,
            self.dial_back_inflight.clone().acquire_owned(),
        )
        .await
        else {
            tracing::info!(
                peer = peer_name.as_str(),
                "dial-back queued too long: local dial-back concurrency slot busy"
            );
            return DialBackOutcome::QueueTimeout;
        };
        let token: [u8; 16] = rand::random();
        let (tx, rx) = tokio::sync::oneshot::channel();
        lock(&self.dialbacks).insert(token, PendingDial { peer, tx });
        let _cleanup = DialCleanup { node: self, token };
        let wait = deadline.min(tokio::time::Instant::now() + DIALBACK_WAIT);
        match tokio::time::timeout_at(wait, ctrl.send(Message::DialBack { token })).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                tracing::info!(
                    peer = peer_name.as_str(),
                    "dial-back failed: control connection closed while sending DialBack"
                );
                return DialBackOutcome::Failed;
            }
            Err(_) => {
                tracing::info!(
                    peer = peer_name.as_str(),
                    "dial-back failed: timed out sending DialBack on control connection"
                );
                return DialBackOutcome::Failed;
            }
        }
        match tokio::time::timeout_at(wait, rx).await {
            Ok(Ok(link)) => {
                if count_stat {
                    self.count("dialbacks", 1);
                }
                DialBackOutcome::Connected(link)
            }
            Ok(Err(_)) => {
                tracing::info!(
                    peer = peer_name.as_str(),
                    "dial-back failed: waiter channel closed"
                );
                DialBackOutcome::Failed
            }
            Err(_) => {
                tracing::info!(
                    peer = peer_name.as_str(),
                    "dial-back failed: peer did not connect back within {}s",
                    DIALBACK_WAIT.as_secs()
                );
                DialBackOutcome::Failed
            }
        }
    }

    /// Re-check a peer currently marked `Reach::Failing` once its pause has
    /// expired (CF-40): tests direct (when due) then dial-back, closes the
    /// probe connection cleanly and updates reachability so `status` and
    /// `doctor` recover without waiting for another build.
    pub(crate) async fn probe_peer(self: Arc<Self>, peer: NodeId) {
        let _guard = ProbeGuard {
            node: self.clone(),
            peer,
        };
        let Some((direct_ok, can_dial_back)) = self.direct_and_dial_back(peer) else {
            return;
        };
        let peer_name = lock(&self.peers)
            .get(&peer)
            .map(|p| crate::proto::log_safe(&p.info.node_name))
            .unwrap_or_else(|| peer.to_hex());
        tracing::info!(
            peer = peer_name.as_str(),
            direct_ok,
            can_dial_back,
            "re-checking job connections"
        );
        let deadline = tokio::time::Instant::now() + OPEN_DEADLINE;
        if direct_ok {
            let d = Self::direct_deadline(deadline, can_dial_back);
            if let Some(mut race) = self.connect_peer(peer, d).await
                && let Some((addr, conn)) = race.next().await
            {
                if let Some(p) = lock(&self.peers).get_mut(&peer) {
                    p.good_addr = Some(addr);
                }
                self.note_reach(peer, Reach::Direct);
                Link::new(conn).close().await;
                return;
            }
            self.note_direct_failed(peer);
        }
        if can_dial_back {
            match self.dial_back_link_inner(peer, deadline, false).await {
                DialBackOutcome::Connected(link) => {
                    self.note_reach(peer, Reach::DialBack);
                    link.close().await;
                    return;
                }
                DialBackOutcome::QueueTimeout => return,
                DialBackOutcome::Failed => {}
            }
        }
        self.note_reach(peer, Reach::Failing);
    }

    /// A connection to `peer` for one request, direct or dialed back, before
    /// `deadline` (the compile cache's downloads).
    pub(crate) async fn open_conn(
        self: &Arc<Self>,
        peer: NodeId,
        deadline: tokio::time::Instant,
    ) -> Option<Link> {
        let (direct_ok, can_dial_back) = self.direct_and_dial_back(peer)?;
        if direct_ok {
            let d = Self::direct_deadline(deadline, can_dial_back);
            if let Some(mut race) = self.connect_peer(peer, d).await
                && let Some((_, conn)) = race.next().await
            {
                return Some(Link::new(conn));
            }
            self.note_direct_failed(peer);
        }
        if !can_dial_back {
            return None;
        }
        match self.dial_back_link(peer, deadline).await {
            DialBackOutcome::Connected(link) => Some(link),
            DialBackOutcome::QueueTimeout | DialBackOutcome::Failed => None,
        }
    }

    /// Send `Reserve` on a fresh job connection and wait for the answer.
    async fn reserve(
        &self,
        mut link: Link,
        job_id: JobId,
        live: &Liveness,
        deadline: tokio::time::Instant,
    ) -> Reservation {
        let started = Instant::now();
        if let Err(e) = link.send(Message::Reserve { job_id }).await {
            accumulate(&mut lock(&live.remote_timing).reserve, started.elapsed());
            tracing::info!("could not send Reserve: {e:#}");
            return Reservation::Failed;
        }
        let wait = deadline.min(tokio::time::Instant::now() + RESERVE_WAIT);
        let reply = tokio::time::timeout_at(wait, link.recv()).await;
        accumulate(&mut lock(&live.remote_timing).reserve, started.elapsed());
        match reply {
            Ok(Some(Message::Reserved { .. })) => {
                // Real progress: a frame from the peer.
                live.touch();
                Reservation::Ok(link)
            }
            Ok(Some(Message::Busy { .. })) => Reservation::Busy,
            _ => {
                tracing::info!("no Reserved from the peer (closed, too slow or another frame)");
                Reservation::Failed
            }
        }
    }

    /// Open the job connection to `peer` and reserve a slot, all before
    /// `deadline`. Direct first (its addresses race, CF-27); when no address
    /// answers, the peer is asked over the control connection to dial back
    /// (CF-34), and for [`DIRECT_RETRY_AFTER`] that comes first.
    pub(crate) async fn open_job_link(
        self: &Arc<Self>,
        peer: NodeId,
        job_id: JobId,
        live: &Liveness,
        deadline: tokio::time::Instant,
    ) -> Option<Link> {
        let (direct_ok, can_dial_back) = self.direct_and_dial_back(peer)?;
        if direct_ok {
            let d = Self::direct_deadline(deadline, can_dial_back);
            let mut answered = false;
            if let Some(mut race) = self.connect_peer(peer, d).await {
                while let Some((addr, conn)) = race.next().await {
                    answered = true;
                    match self.reserve(Link::new(conn), job_id, live, deadline).await {
                        Reservation::Ok(link) => {
                            if let Some(p) = lock(&self.peers).get_mut(&peer) {
                                p.good_addr = Some(addr);
                            }
                            self.note_reach(peer, Reach::Direct);
                            return Some(link);
                        }
                        Reservation::Busy => return None,
                        Reservation::Failed => continue,
                    }
                }
            }
            // The peer answered but did not take the job: a connection the
            // other way round would not change that.
            if answered {
                return None;
            }
            self.note_direct_failed(peer);
        }
        let link = if can_dial_back {
            match self.dial_back_link(peer, deadline).await {
                DialBackOutcome::Connected(link) => Some(link),
                DialBackOutcome::QueueTimeout => return None,
                DialBackOutcome::Failed => None,
            }
        } else {
            None
        };
        let Some(link) = link else {
            self.note_job_connect_failed(peer);
            return None;
        };
        match self.reserve(link, job_id, live, deadline).await {
            Reservation::Ok(link) => {
                self.note_reach(peer, Reach::DialBack);
                Some(link)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
