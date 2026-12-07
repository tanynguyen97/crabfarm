//! Peer state and reachability transitions.

use super::{CACHE_ASKS_PER_PEER, MAX_DIALBACK_INFLIGHT_PER_PEER, Reach, lock, unix_now};
use crate::proto::{BlobHash, Message, NodeId, PeerInfo, Status};
use crate::scheduler::{self, JobNeeds};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// What the node knows about one peer.
pub struct PeerState {
    pub info: PeerInfo,
    pub host_triple: String,
    pub status: Option<Status>,
    pub(crate) farm_host: Option<bool>,
    /// Earliest next optional role query, shared by live control connections.
    pub(super) farm_role_retry_at: Option<Instant>,
    /// Live control connections (inbound and outbound).
    pub conns: u32,
    /// EWMA of upload throughput to this peer, bits per second.
    pub bandwidth_bps: u64,
    /// Jobs this node has reserved or is about to reserve there.
    pub pending: u32,
    /// Blobs this node already sent to the peer (they stay in its store).
    pub sent: HashSet<BlobHash>,
    /// The address a job connection last opened on first; tried first next time.
    pub good_addr: Option<String>,
    /// A cache question to this peer went unanswered: not asked again until then.
    pub cache_slow_until: Option<Instant>,
    /// Senders of the live control connections: cache questions travel on
    /// them (already authenticated, no new handshake per question).
    pub ctrl: Vec<(u64, tokio::sync::mpsc::Sender<Message>)>,
    /// Cache questions waiting for their answer, by key.
    pub cache_waiters: HashMap<[u8; 32], Vec<tokio::sync::oneshot::Sender<Option<u64>>>>,
    /// At most [`CACHE_ASKS_PER_PEER`] questions to this peer at once.
    pub cache_ask: Arc<Semaphore>,
    /// How job connections to this peer got through last (CF-34).
    pub(crate) reach: Reach,
    /// Consecutive job-link connection failures since the last success (CF-40).
    pub(crate) reach_failures: u32,
    /// Outgoing dial-back handshakes in flight to this peer at once (CF-40).
    pub dial_back_sem: Arc<Semaphore>,
    /// True while a housekeeping reachability probe is in flight for this peer.
    pub(crate) probing: bool,
    /// A direct connection failed: until then, ask for a dial-back at once.
    pub(crate) direct_failed_until: Option<Instant>,
    /// Neither way worked: until then the peer gets no jobs.
    pub(crate) unreachable_until: Option<Instant>,
}

impl PeerState {
    pub(crate) fn set_reach(&mut self, reach: Reach, now: Instant) {
        self.reach = reach;
        match reach {
            Reach::Direct => {
                self.reach_failures = 0;
                self.direct_failed_until = None;
                self.unreachable_until = None;
            }
            Reach::DialBack | Reach::Untried => {
                self.reach_failures = 0;
                self.unreachable_until = None;
            }
            Reach::Failing => self.unreachable_until = Some(now + UNREACHABLE_PAUSE),
        }
    }

    pub(crate) fn connect_failed(&mut self, now: Instant) -> bool {
        let fail = record_connect_failure(self.reach, &mut self.reach_failures);
        if fail {
            self.set_reach(Reach::Failing, now);
        }
        fail
    }

    pub(super) fn begin_probe(&mut self, now: Instant) -> bool {
        if self.conns == 0
            || self.probing
            || self.reach != Reach::Failing
            || self.unreachable_until.is_some_and(|until| until > now)
        {
            return false;
        }
        self.probing = true;
        true
    }
    #[cfg(test)]
    pub(crate) fn new_for_test(id: crate::proto::NodeId, name: &str) -> PeerState {
        PeerState::new(PeerInfo {
            node_id: id,
            node_name: name.to_string(),
            addrs: Vec::new(),
            last_seen: super::unix_now(),
        })
    }

    pub(super) fn new(info: PeerInfo) -> PeerState {
        PeerState {
            info,
            host_triple: String::new(),
            status: None,
            farm_host: None,
            farm_role_retry_at: None,
            conns: 0,
            bandwidth_bps: crate::scheduler::DEFAULT_BANDWIDTH_BPS,
            pending: 0,
            sent: HashSet::new(),
            good_addr: None,
            cache_slow_until: None,
            ctrl: Vec::new(),
            cache_waiters: HashMap::new(),
            cache_ask: Arc::new(Semaphore::new(CACHE_ASKS_PER_PEER)),
            reach: Reach::Untried,
            reach_failures: 0,
            dial_back_sem: Arc::new(Semaphore::new(MAX_DIALBACK_INFLIGHT_PER_PEER)),
            probing: false,
            direct_failed_until: None,
            unreachable_until: None,
        }
    }
}

/// A peer that could not be reached either way gets no jobs for this long.
pub(crate) const UNREACHABLE_PAUSE: Duration = Duration::from_secs(60);

/// Pure transition rule for job connections (CF-40):
/// an untried or already-failing peer marks `Failing` on the first failure,
/// while an already-working peer (`Direct` or `DialBack`) absorbs one
/// transient failure before being paused.
pub(crate) fn record_connect_failure(reach: Reach, failures: &mut u32) -> bool {
    *failures = failures.saturating_add(1);
    matches!(reach, Reach::Untried | Reach::Failing) || *failures >= 2
}

/// Owns volatile peer registration and accounting.
#[derive(Clone)]
pub(crate) struct PeerRegistry(Arc<Mutex<HashMap<NodeId, PeerState>>>);
impl std::ops::Deref for PeerRegistry {
    type Target = Arc<Mutex<HashMap<NodeId, PeerState>>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
pub(crate) struct PeerView {
    pub(crate) id: NodeId,
    pub(crate) free: u32,
    pub(crate) speed: u32,
    pub(crate) bandwidth: u64,
}

impl PeerRegistry {
    pub(crate) fn new(table: Arc<Mutex<HashMap<NodeId, PeerState>>>) -> Self {
        Self(table)
    }

    pub(crate) fn placement(&self, needs: &JobNeeds<'_>, now: Instant) -> (Vec<PeerView>, bool) {
        let mut any = false;
        let mut views = Vec::new();
        for (id, p) in lock(self).iter() {
            let Some(status) = &p.status else { continue };
            if p.conns == 0
                || p.unreachable_until.is_some_and(|until| until > now)
                || !scheduler::eligible(status, needs)
            {
                continue;
            }
            any = true;
            let free = status
                .slots_total
                .saturating_sub(status.slots_busy)
                .saturating_sub(p.pending);
            if free > 0 {
                views.push(PeerView {
                    id: *id,
                    free,
                    speed: status.speed.max(1),
                    bandwidth: p.bandwidth_bps,
                });
            }
        }
        views.sort_by_key(|view| view.id);
        (views, any)
    }

    pub(crate) fn candidates(
        &self,
        views: &[PeerView],
        inputs: &[crate::proto::InputFile],
    ) -> Vec<scheduler::Candidate> {
        let peers = lock(self);
        views
            .iter()
            .map(|view| {
                let sent = peers.get(&view.id).map(|peer| &peer.sent);
                scheduler::Candidate {
                    free_slots: view.free,
                    speed: view.speed,
                    upload_bytes: inputs
                        .iter()
                        .filter(|input| !sent.is_some_and(|hashes| hashes.contains(&input.hash)))
                        .map(|input| input.size)
                        .sum(),
                    bandwidth_bps: view.bandwidth,
                }
            })
            .collect()
    }

    pub(crate) fn probes_due(&self, now: Instant) -> Vec<(NodeId, ProbeGuard)> {
        lock(self)
            .iter_mut()
            .filter_map(|(&id, peer)| peer.begin_probe(now).then(|| (id, self.probe_guard(id))))
            .collect()
    }

    pub(crate) fn probe_guard(&self, peer: NodeId) -> ProbeGuard {
        ProbeGuard {
            registry: self.clone(),
            peer,
        }
    }

    pub(crate) fn note_direct_failed(&self, peer: NodeId, now: Instant) {
        const DIRECT_RETRY_AFTER: Duration = Duration::from_secs(300);
        if let Some(peer) = lock(self).get_mut(&peer) {
            peer.direct_failed_until = Some(now + DIRECT_RETRY_AFTER);
        }
    }

    pub(crate) fn reserve(&self, peer: NodeId) -> Option<PendingGuard> {
        lock(self).get_mut(&peer)?.pending += 1;
        Some(PendingGuard {
            registry: self.clone(),
            peer,
        })
    }
    pub(super) fn register(
        &self,
        peer: NodeId,
        name: &str,
        host: &str,
        tx: tokio::sync::mpsc::Sender<Message>,
    ) -> ControlGuard {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.peer_connected(peer, name, host, Some((id, tx)));
        ControlGuard {
            registry: self.clone(),
            peer,
            id,
        }
    }
    pub(super) fn peer_connected(
        &self,
        id: NodeId,
        name: &str,
        host: &str,
        control: Option<(u64, tokio::sync::mpsc::Sender<Message>)>,
    ) {
        let mut peers = lock(self);
        let e = peers.entry(id).or_insert_with(|| {
            PeerState::new(PeerInfo {
                node_id: id,
                node_name: name.to_string(),
                addrs: Vec::new(),
                last_seen: unix_now(),
            })
        });
        let was_offline = e.conns == 0;
        e.conns += 1;
        e.ctrl.extend(control);
        e.info.node_name = name.to_string();
        e.info.last_seen = unix_now();
        e.host_triple = host.to_string();
        // A reconnect after being offline means the network may have recovered
        // (CF-40); duplicate control connections do not reset an active pause.
        if was_offline {
            e.reach_failures = 0;
            if e.reach == Reach::Failing {
                e.reach = Reach::Untried;
                e.unreachable_until = None;
            }
        }
        tracing::info!(
            peer = crate::proto::log_safe(name).as_str(),
            "peer connected"
        );
    }

    pub(super) fn peer_disconnected(&self, id: NodeId, control: Option<u64>) {
        let mut peers = lock(self);
        if let Some(e) = peers.get_mut(&id) {
            if let Some(id) = control {
                e.ctrl.retain(|(key, _)| *key != id);
            }
            if e.ctrl.is_empty() {
                e.cache_waiters.clear();
            }
            e.conns = e.conns.saturating_sub(1);
            if e.conns == 0 {
                e.status = None;
                e.farm_host = None;
                e.farm_role_retry_at = None;
                tracing::info!(
                    peer = crate::proto::log_safe(&e.info.node_name).as_str(),
                    "peer disconnected"
                );
            }
        }
    }
}
pub(crate) struct PendingGuard {
    registry: PeerRegistry,
    peer: NodeId,
}
impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Some(peer) = lock(&self.registry).get_mut(&self.peer) {
            peer.pending = peer.pending.saturating_sub(1);
        }
    }
}
pub(super) struct ControlGuard {
    registry: PeerRegistry,
    peer: NodeId,
    id: u64,
}
impl Drop for ControlGuard {
    fn drop(&mut self) {
        self.registry.peer_disconnected(self.peer, Some(self.id));
    }
}

pub(crate) struct ProbeGuard {
    registry: PeerRegistry,
    peer: NodeId,
}
impl Drop for ProbeGuard {
    fn drop(&mut self) {
        if let Some(p) = lock(&self.registry).get_mut(&self.peer) {
            p.probing = false;
        }
    }
}
