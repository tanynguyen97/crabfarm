//! The node daemon (DESIGN sections 2, 4, 9, 10): peer listener, control
//! connections and gossip, status, local IPC. Job execution for peers lives in
//! `executor`, job submission for local wrappers in `submitter`.

use crate::cas::BlobStore;
use crate::ccache::Ccache;
use crate::config::Config;
use crate::depgraph::DepGraph;
use crate::discovery::PeerBook;
use crate::exec::NodeJobserver;
use crate::farm::{Identity, Invites};
use crate::inputs::HashCache;
use crate::link::Link;
use crate::proto::NodeId;
use crate::toolchain::Toolchains;
use crate::transport::TlsContext;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, Semaphore, watch};
use tokio_util::sync::CancellationToken;

mod admission;
mod cache;
mod cache_policy;
pub(crate) mod capacity;
mod control;
mod dialing;
mod listeners;
mod logging;
mod machine_tests;
mod maintenance;
mod peers;
mod retained;
mod runtime;
mod settings;
pub(crate) use capacity::CapacityPermit;
pub(crate) use settings::RuntimeSettings;
mod status;
mod update_idle;
pub(crate) use update_idle::Work;

use admission::RateLimitedLog;
pub use admission::{InboundLimits, InboundPermit};
pub use cache::CACHE_ASKS_PER_PEER;
pub use logging::init_logging;
pub use peers::PeerState;
#[cfg(test)]
pub(crate) use peers::record_connect_failure;
pub(crate) use peers::{PeerRegistry, PeerView, PendingGuard, ProbeGuard};
pub use runtime::run;
pub use status::SlotGuard;

/// Status push interval while either side has work, and otherwise.
const STATUS_BUSY: Duration = Duration::from_secs(1);
const STATUS_IDLE: Duration = Duration::from_secs(10);
/// A control connection with no frame (status included) for this long is dead.
const CONTROL_SILENCE: Duration = Duration::from_secs(60);
/// A job connection with no frame in either direction for this long is closed
/// (the executor lifts it while rustc runs; the job timeout bounds that).
const JOB_IDLE: Duration = Duration::from_secs(600);
/// Inbound connections served at once, and of those the ones that have not yet
/// proved to be a farm member (TLS and first frame pending, or a join).
const MAX_INBOUND: usize = 256;
const MAX_UNAUTHENTICATED: usize = 8;
/// IPC connections that may wait for `IpcAuth` at once (CF-19, CF-44): sized
/// to cover `cargo_cmd::MAX_JOBS` (128) so a parallel build burst never drops
/// wrappers at accept.
pub const MAX_IPC_UNAUTHENTICATED: usize = 128;
/// How long an inbound connection may take to say what it is.
const FIRST_MESSAGE: Duration = Duration::from_secs(10);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Cap for the per-peer set of blobs known to be on the peer.
pub const MAX_SENT_HASHES: usize = 200_000;
/// Dial-back handshakes this node opens at once for peers (CF-34, CF-40); the
/// permit is released as soon as `Dialed` is sent, before serving the job, so
/// concurrent remote jobs are bounded by `cfg.slots` rather than this cap.
const MAX_DIALBACKS: usize = 16;
/// Outgoing dial-back handshakes in flight from this submitter (CF-40): kept
/// below `MAX_UNAUTHENTICATED` (8) so a parallel build burst never overflows
/// this node's inbound accept cap.
pub const MAX_DIALBACK_INFLIGHT_PER_PEER: usize = 4;
pub const MAX_DIALBACK_INFLIGHT_TOTAL: usize = 6;
/// How long a dial-back may take from the request to the `Dialed` frame.
pub const DIALBACK_WAIT: Duration = Duration::from_secs(6);

/// How job and cache connections to a peer get through (CF-34), shown by
/// `crabfarm status`. A peer behind a VPN or NAT is often reachable only one
/// way; the control connection may come from the other side.
pub use crabfarm_protocol::reach::Reach;

/// A dial-back this node asked for and waits on.
pub struct PendingDial {
    pub peer: NodeId,
    pub tx: tokio::sync::oneshot::Sender<Link>,
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct Node {
    pub(crate) tasks: crate::tasks::Tasks,
    pub(crate) update_idle: Arc<update_idle::UpdateIdle>,
    pub(crate) cleanup: crate::cleanup::Cleanup,
    pub data_dir: PathBuf,
    pub cfg: Config,
    pub(crate) live_settings: Mutex<RuntimeSettings>,
    settings_reload: Mutex<()>,
    pub(crate) settings_changed: Notify,
    pub(crate) cache_maintenance: Notify,
    pub id: Identity,
    pub tls: TlsContext,
    pub host_triple: String,
    pub store: BlobStore,
    /// Lazily opened compile cache, retained across policy changes. The live
    /// policy gates new operations; readers keep an Arc during disk I/O.
    pub(crate) ccache: std::sync::RwLock<Option<Arc<Ccache>>>,
    /// Cache questions this node has in flight / cache entries it serves at once.
    pub cache_ask_sem: Arc<Semaphore>,
    pub cache_serve_sem: Arc<Semaphore>,
    /// Entry downloads this node starts at once (each opens a connection
    /// that counts against the peer's unauthenticated limit while it connects).
    pub cache_fetch_sem: Arc<Semaphore>,
    /// Questions from peers answered at once.
    pub cache_probe_sem: Arc<Semaphore>,
    pub jobserver: NodeJobserver,
    pub toolchains: Toolchains,
    pub(crate) peers: PeerRegistry,
    book: Mutex<PeerBook>,
    dialers: Mutex<HashSet<String>>,
    pub depgraph: Arc<Mutex<DepGraph>>,
    pub hashes: Arc<Mutex<HashCache>>,
    /// FIFO permits for local rustc runs (`config.local_slots`).
    pub(crate) local_sem: Arc<capacity::Capacity>,
    pub(crate) resources: crate::resources::Resources,
    pub(crate) queued_local: AtomicU32,
    /// Remote jobs currently reserved or running on this node.
    pub serving: AtomicU32,
    pub running_local: AtomicU32,
    pub running_remote: AtomicU32,
    counters: Mutex<BTreeMap<String, u64>>,
    // All writes to the live running counters and history share this lock.
    running_history: Mutex<status::RunningHistory>,
    instance: u64,
    pub activity: Mutex<crate::activity::History>,
    invites: Mutex<Invites>,
    /// Limits concurrent input collection and hashing.
    pub prep_sem: Semaphore,
    pub(crate) machine_test_sem: Semaphore,
    /// Ideal Remote Build admission capacity: retained hosts admit two complete
    /// builds, everything else (including disabled hosting) has one gate that
    /// refuses before taking a permit.
    pub(crate) remote_build_sem: Arc<capacity::Capacity>,
    workspace_leases: retained::Leases,
    build_history: Mutex<std::collections::VecDeque<remote_build::Record>>,
    status_tx: watch::Sender<u64>,
    pub shutdown: CancellationToken,
    pub listen_addr: SocketAddr,
    inbound: InboundLimits,
    /// A configured static peer is on this machine, so gossiped loopback
    /// addresses are meant (CF-19).
    allow_loopback_gossip: bool,
    /// Dial-backs this node asked peers for, by token (CF-34).
    pub dialbacks: Mutex<HashMap<[u8; 16], PendingDial>>,
    /// Dial-back handshakes this node makes for peers at once (released before
    /// the job runs, CF-40).
    dialback_sem: Arc<Semaphore>,
    /// Outgoing dial-back handshakes this submitter has in flight across all
    /// peers (CF-40).
    pub dial_back_inflight: Arc<Semaphore>,
    /// Distinct unknown dependency paths already logged at INFO (capped, CF-45).
    pub logged_unknown_deps: Mutex<HashSet<crate::proto::ClientPath>>,
    inbound_refused_log: RateLimitedLog,
    dialback_refused_log: RateLimitedLog,
    ipc_refused_log: RateLimitedLog,
}

impl Node {
    pub(crate) fn peer_registry(&self) -> PeerRegistry {
        self.peers.clone()
    }
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding one of these locks leaves plain data behind.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Addresses other machines can reach a node listening on `listen` at.
/// A wildcard listen address expands to the non-loopback IPv4 addresses.
pub fn reachable_addrs(listen: SocketAddr) -> Vec<String> {
    if !listen.ip().is_unspecified() {
        return vec![listen.to_string()];
    }
    lan_ipv4s()
        .into_iter()
        .map(|ip| format!("{ip}:{}", listen.port()))
        .collect()
}

/// Non-loopback, non-link-local IPv4 addresses of this machine.
pub fn lan_ipv4s() -> Vec<std::net::Ipv4Addr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(v4) if !v4.is_link_local() => Some(v4),
            _ => None,
        })
        .collect()
}

pub use crabfarm_platform::node_lock::NodeLock;

mod remote_build;
#[cfg(test)]
pub(crate) mod tests;
