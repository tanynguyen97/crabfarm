//! Peer state and reachability transitions.

use super::{CACHE_ASKS_PER_PEER, MAX_DIALBACK_INFLIGHT_PER_PEER, Reach};
use crate::proto::{BlobHash, Message, PeerInfo, Status};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;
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
            Reach::Failing => {
                self.unreachable_until = Some(now + crate::submitter::UNREACHABLE_PAUSE)
            }
        }
    }

    pub(crate) fn connect_failed(&mut self, now: Instant) -> bool {
        let fail = crate::submitter::record_connect_failure(self.reach, &mut self.reach_failures);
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
