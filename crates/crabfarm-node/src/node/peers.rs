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
    /// Last version advertised directly by this peer; never learned from gossip.
    version: Option<String>,
    /// Direct Hello protocol version from this peer (0 if unknown).
    pub(crate) proto: u16,
    pub(crate) esbuild_tools: Vec<crate::proto::EsbuildToolId>,
    pub(super) esbuild_retry_at: Option<Instant>,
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
            version: None,
            proto: 0,
            esbuild_tools: Vec::new(),
            esbuild_retry_at: None,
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
#[derive(Clone, Default)]
pub(crate) struct PeerRegistry(Arc<Mutex<HashMap<NodeId, PeerState>>>);
pub(crate) struct PeerView {
    pub(crate) id: NodeId,
    pub(crate) free: u32,
    pub(crate) speed: u32,
    pub(crate) bandwidth: u64,
}

#[cfg(test)]
pub(crate) struct PeerTestSnapshot {
    pub(crate) farm_host: Option<bool>,
    pub(crate) direct_failed_until: Option<Instant>,
    pub(crate) reach: Reach,
    pub(crate) reach_failures: u32,
    pub(crate) probing: bool,
}

impl PeerRegistry {
    pub(crate) fn infos(&self) -> Vec<PeerInfo> {
        lock(&self.0).values().map(|p| p.info.clone()).collect()
    }

    pub(crate) fn merge_book(&self, book: &[PeerInfo], own: NodeId) -> Vec<NodeId> {
        let mut peers = lock(&self.0);
        let mut to_dial = Vec::new();
        for p in book {
            if p.node_id == own {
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
        to_dial
    }

    pub(crate) fn has_control(&self, id: NodeId) -> bool {
        lock(&self.0).get(&id).is_some_and(|p| p.conns > 0)
    }

    pub(crate) fn update_status(&self, id: NodeId, status: Status) {
        if let Some(p) = lock(&self.0).get_mut(&id) {
            p.info.last_seen = unix_now();
            p.status = Some(status);
        }
    }

    pub(crate) fn status_infos(&self) -> Vec<(PeerInfo, Option<Status>)> {
        lock(&self.0)
            .values()
            .map(|p| {
                (
                    p.info.clone(),
                    if p.conns > 0 { p.status.clone() } else { None },
                )
            })
            .collect()
    }

    pub(crate) fn append_status_counters(&self, counters: &mut Vec<(String, u64)>) {
        use crabfarm_protocol::status::{append_node_version, append_peer_farm_host};
        for (&id, p) in lock(&self.0).iter() {
            if p.conns > 0
                && let Some(host) = p.farm_host
            {
                append_peer_farm_host(counters, id, host);
            }
            if let Some(version) = &p.version {
                append_node_version(counters, Some(id), version);
            }
            counters.push((format!("reach.{}", id.to_hex()), p.reach.code()));
        }
    }

    pub(crate) fn connection_snapshot(
        &self,
        peer: NodeId,
    ) -> Option<(Vec<String>, Option<String>, String)> {
        let peers = lock(&self.0);
        let p = peers.get(&peer)?;
        Some((
            p.info.addrs.clone(),
            p.good_addr.clone(),
            crate::proto::log_safe(&p.info.node_name),
        ))
    }

    pub(crate) fn name(&self, peer: NodeId) -> String {
        lock(&self.0)
            .get(&peer)
            .map(|p| crate::proto::log_safe(&p.info.node_name))
            .unwrap_or_else(|| peer.to_hex())
    }

    pub(crate) fn direct_and_dial_back(&self, peer: NodeId, now: Instant) -> Option<(bool, bool)> {
        let peers = lock(&self.0);
        let p = peers.get(&peer)?;
        Some((
            p.direct_failed_until.is_none_or(|t| t <= now),
            !p.ctrl.is_empty(),
        ))
    }

    pub(crate) fn dial_back_target(
        &self,
        peer: NodeId,
    ) -> Option<(tokio::sync::mpsc::Sender<Message>, Arc<Semaphore>, String)> {
        let peers = lock(&self.0);
        let p = peers.get(&peer)?;
        let name = crate::proto::log_safe(&p.info.node_name);
        let Some((_, ctrl)) = p.ctrl.first() else {
            tracing::info!(
                peer = name.as_str(),
                "dial-back failed: no live control connection"
            );
            return None;
        };
        Some((ctrl.clone(), p.dial_back_sem.clone(), name))
    }

    pub(crate) fn note_reach(&self, peer: NodeId, reach: Reach, now: Instant) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            if p.reach != reach {
                tracing::info!(
                    peer = crate::proto::log_safe(&p.info.node_name).as_str(),
                    "job connections: {reach:?}"
                );
            }
            p.set_reach(reach, now);
        }
    }

    pub(crate) fn connect_failed(&self, peer: NodeId, now: Instant) -> Option<(bool, String, u32)> {
        let mut peers = lock(&self.0);
        let p = peers.get_mut(&peer)?;
        let fail = p.connect_failed(now);
        Some((
            fail,
            crate::proto::log_safe(&p.info.node_name),
            p.reach_failures,
        ))
    }

    pub(crate) fn good_address(&self, peer: NodeId, addr: String) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            p.good_addr = Some(addr);
        }
    }

    pub(crate) fn note_sent(&self, peer: NodeId, inputs: &[crate::proto::InputFile]) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            if p.sent.len() > super::MAX_SENT_HASHES {
                p.sent.clear();
            }
            p.sent.extend(inputs.iter().map(|i| i.hash));
        }
    }

    pub(crate) fn note_bandwidth(&self, peer: NodeId, bps: u64) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            let blended = (p.bandwidth_bps as f64 * 0.7 + bps as f64 * 0.3) as u64;
            p.bandwidth_bps = blended.clamp(1_000_000, 100_000_000_000);
        }
    }

    pub(crate) fn cache_candidates(&self, now: Instant, limit: usize) -> Vec<NodeId> {
        let peers = lock(&self.0);
        let mut ids: Vec<_> = peers
            .iter()
            .filter(|(_, p)| {
                p.conns > 0
                    && p.status.is_some()
                    && !p.ctrl.is_empty()
                    && p.cache_slow_until.is_none_or(|t| t <= now)
            })
            .map(|(id, _)| *id)
            .collect();
        ids.sort();
        ids.truncate(limit);
        ids
    }

    pub(crate) fn mark_cache_slow(&self, ids: impl Iterator<Item = NodeId>, until: Instant) {
        let mut peers = lock(&self.0);
        for id in ids {
            if let Some(p) = peers.get_mut(&id) {
                p.cache_slow_until = Some(until);
            }
        }
    }

    pub(super) fn begin_role_query(&self, peer: NodeId, now: Instant, retry: Duration) -> bool {
        let mut peers = lock(&self.0);
        let Some(p) = peers.get_mut(&peer) else {
            return false;
        };
        if p.conns == 0 || p.farm_host.is_some() || p.farm_role_retry_at.is_some_and(|t| t > now) {
            return false;
        }
        p.farm_role_retry_at = Some(now + retry);
        true
    }

    pub(super) fn set_role(&self, peer: NodeId, role: bool) {
        if let Some(p) = lock(&self.0).get_mut(&peer)
            && p.conns > 0
        {
            p.farm_host = Some(role);
        }
    }

    pub(crate) fn set_proto(&self, peer: NodeId, proto: u16) {
        if let Some(p) = lock(&self.0).get_mut(&peer)
            && p.conns > 0
        {
            p.proto = proto;
        }
    }

    pub(crate) fn begin_esbuild_query(&self, peer: NodeId, now: Instant, retry: Duration) -> bool {
        let mut peers = lock(&self.0);
        let Some(p) = peers.get_mut(&peer) else {
            return false;
        };
        if p.conns == 0 || p.proto < 20 || p.esbuild_retry_at.is_some_and(|t| t > now) {
            return false;
        }
        p.esbuild_retry_at = Some(now + retry);
        true
    }

    pub(crate) fn set_esbuild_tools(&self, peer: NodeId, tools: Vec<crate::proto::EsbuildToolId>) {
        if let Some(p) = lock(&self.0).get_mut(&peer)
            && p.conns > 0
        {
            p.esbuild_tools = tools;
        }
    }

    pub(crate) fn has_online_esbuild_peer(&self, version: &str) -> bool {
        lock(&self.0).values().any(|p| {
            p.conns > 0
                && p.proto >= 20
                && p.esbuild_tools.iter().any(|t| t.version == version)
                && p.status.as_ref().is_some_and(|s| s.accepting)
        })
    }

    pub(crate) fn esbuild_candidates(&self, version: &str, now: Instant) -> Vec<NodeId> {
        let mut ranked: Vec<(bool, u32, std::cmp::Reverse<u32>, NodeId)> = lock(&self.0)
            .iter()
            .filter_map(|(&id, p)| {
                let status = p.status.as_ref()?;
                if p.conns == 0
                    || p.proto < 20
                    || !status.accepting
                    || p.unreachable_until.is_some_and(|until| until > now)
                    || !p.esbuild_tools.iter().any(|t| t.version == version)
                {
                    return None;
                }
                let free = status.slots_busy.saturating_add(p.pending) < status.slots_total;
                if !free && status.slots_total == 0 {
                    return None;
                }
                Some((
                    !free,
                    status.queue_len.saturating_add(p.pending),
                    std::cmp::Reverse(status.speed),
                    id,
                ))
            })
            .collect();
        ranked.sort();
        ranked.into_iter().map(|(_, _, _, id)| id).collect()
    }

    pub(super) fn online_status(&self, peer: NodeId) -> Option<Status> {
        lock(&self.0)
            .get(&peer)
            .filter(|p| p.conns > 0)
            .and_then(|p| p.status.clone())
    }

    pub(super) fn cache_semaphore(&self, peer: NodeId) -> Option<Arc<Semaphore>> {
        Some(lock(&self.0).get(&peer)?.cache_ask.clone())
    }

    pub(super) fn register_cache_waiter(
        &self,
        peer: NodeId,
        key: [u8; 32],
        tx: tokio::sync::oneshot::Sender<Option<u64>>,
    ) -> Option<tokio::sync::mpsc::Sender<Message>> {
        let mut peers = lock(&self.0);
        let p = peers.get_mut(&peer)?;
        let ctrl = p.ctrl.first()?.1.clone();
        let waiting = p.cache_waiters.entry(key).or_default();
        waiting.retain(|w| !w.is_closed());
        waiting.push(tx);
        Some(ctrl)
    }

    pub(super) fn clean_cache_waiters(&self, peer: NodeId, key: [u8; 32]) {
        if let Some(p) = lock(&self.0).get_mut(&peer)
            && let Some(w) = p.cache_waiters.get_mut(&key)
        {
            w.retain(|w| !w.is_closed());
            if w.is_empty() {
                p.cache_waiters.remove(&key);
            }
        }
    }

    pub(super) fn answer_cache_waiters(&self, peer: NodeId, key: [u8; 32], have: Option<u64>) {
        let waiting = lock(&self.0)
            .get_mut(&peer)
            .and_then(|p| p.cache_waiters.remove(&key))
            .unwrap_or_default();
        for w in waiting {
            let _ = w.send(have);
        }
    }

    #[cfg(test)]
    pub(crate) fn insert_test_peer(&self, peer: PeerState) {
        lock(&self.0).insert(peer.info.node_id, peer);
    }

    #[cfg(test)]
    pub(crate) fn test_peer(&self, peer: NodeId) -> Option<PeerTestSnapshot> {
        lock(&self.0).get(&peer).map(|p| PeerTestSnapshot {
            farm_host: p.farm_host,
            direct_failed_until: p.direct_failed_until,
            reach: p.reach,
            reach_failures: p.reach_failures,
            probing: p.probing,
        })
    }

    #[cfg(test)]
    pub(crate) fn test_set_direct_pause(&self, peer: NodeId, until: Instant) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            p.direct_failed_until = Some(until);
        }
    }

    #[cfg(test)]
    pub(crate) fn test_set_addresses(&self, peer: NodeId, addrs: Vec<String>) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            p.info.addrs = addrs;
        }
    }

    #[cfg(test)]
    pub(crate) fn test_failing(&self, peer: NodeId, until: Instant, failures: u32) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            p.reach = Reach::Failing;
            p.reach_failures = failures;
            p.unreachable_until = Some(until);
        }
    }

    #[cfg(test)]
    pub(crate) fn test_probe_control(
        &self,
        peer: NodeId,
        tx: tokio::sync::mpsc::Sender<Message>,
        now: Instant,
    ) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            p.reach = Reach::Failing;
            p.probing = true;
            p.direct_failed_until = Some(now + Duration::from_secs(300));
            p.unreachable_until = Some(now - Duration::from_secs(1));
            p.ctrl.push((1, tx));
        }
    }

    #[cfg(test)]
    pub(super) fn test_clear_controls(&self, peer: NodeId) {
        if let Some(p) = lock(&self.0).get_mut(&peer) {
            p.ctrl.clear();
        }
    }

    #[cfg(test)]
    pub(super) fn test_has_cache_waiters(&self, peer: NodeId) -> bool {
        lock(&self.0)
            .get(&peer)
            .is_some_and(|p| !p.cache_waiters.is_empty())
    }

    pub(crate) fn placement(&self, needs: &JobNeeds<'_>, now: Instant) -> (Vec<PeerView>, bool) {
        let mut any = false;
        let mut views = Vec::new();
        for (id, p) in lock(&self.0).iter() {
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
        let peers = lock(&self.0);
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
        lock(&self.0)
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
        if let Some(peer) = lock(&self.0).get_mut(&peer) {
            peer.direct_failed_until = Some(now + DIRECT_RETRY_AFTER);
        }
    }

    pub(crate) fn reserve(&self, peer: NodeId) -> Option<PendingGuard> {
        lock(&self.0).get_mut(&peer)?.pending += 1;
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
        version: &str,
        tx: tokio::sync::mpsc::Sender<Message>,
    ) -> ControlGuard {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.peer_connected(peer, name, host, version, Some((id, tx)));
        ControlGuard {
            registry: self.clone(),
            peer,
            id,
        }
    }
    pub(crate) fn peer_connected(
        &self,
        id: NodeId,
        name: &str,
        host: &str,
        version: &str,
        control: Option<(u64, tokio::sync::mpsc::Sender<Message>)>,
    ) {
        let mut peers = lock(&self.0);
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
        e.version = crabfarm_protocol::status::valid_node_version(version).then(|| version.into());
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
        let mut peers = lock(&self.0);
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
                e.proto = 0;
                e.esbuild_tools.clear();
                e.esbuild_retry_at = None;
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
        if let Some(peer) = lock(&self.registry.0).get_mut(&self.peer) {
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
        if let Some(p) = lock(&self.registry.0).get_mut(&self.peer) {
            p.probing = false;
        }
    }
}

#[cfg(test)]
mod tests;
