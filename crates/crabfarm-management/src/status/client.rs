//! Authenticated status sampling with a reusable IPC connection.

use super::unresponsive_note;
use crate::ipc;
use crate::proto::{Message, PeerInfo, Status};
use std::future::Future;
use std::path::Path;

/// One status reply from the local node.
#[derive(Clone, Debug)]
pub struct StatusReply {
    pub local: Status,
    pub peers: Vec<(PeerInfo, Option<Status>)>,
    pub counters: Vec<(String, u64)>,
}

impl StatusReply {
    pub fn counter(&self, key: &str) -> Option<u64> {
        counter(&self.counters, key)
    }
    /// Values that the node actually reported; missing fields stay unknown.
    pub fn active_settings(&self) -> ActiveSettings {
        ActiveSettings {
            slots: self.local.slots_total,
            accepting: self.local.accepting,
            local_slots: self
                .counter("local_slots")
                .and_then(|value| value.try_into().ok()),
            build_mode: self
                .counter("build_mode")
                .and_then(crate::config::BuildMode::from_code),
            proc_macro_policy: flag(&self.counters, "proc_macro_strict").map(|strict| {
                if strict {
                    crate::config::ProcMacroPolicy::Strict
                } else {
                    crate::config::ProcMacroPolicy::Sandbox
                }
            }),
            cache: flag(&self.counters, "cache_configured"),
            retain_blobs: flag(&self.counters, "retain_blobs"),
            cache_worktrees: flag(&self.counters, "cache_worktrees"),
            cache_max_gb: self.counter("cache_max_gb"),
            cache_entries_max_gb: self.counter("cache_entries_max_gb"),
        }
    }

    pub fn instance(&self) -> Option<u64> {
        instance(&self.counters)
    }

    /// Compatibility view for callers choosing defaults from the saved file.
    pub fn effective_settings(&self, saved: &crate::config::Config) -> crate::config::Config {
        self.active_settings().with_saved_defaults(saved)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveSettings {
    pub slots: u32,
    pub accepting: bool,
    pub local_slots: Option<u32>,
    pub build_mode: Option<crate::config::BuildMode>,
    pub proc_macro_policy: Option<crate::config::ProcMacroPolicy>,
    pub cache: Option<bool>,
    pub retain_blobs: Option<bool>,
    pub cache_worktrees: Option<bool>,
    pub cache_max_gb: Option<u64>,
    pub cache_entries_max_gb: Option<u64>,
}

impl ActiveSettings {
    pub fn cache_policy(self) -> Option<crate::settings::CacheSettings> {
        Some(crate::settings::CacheSettings {
            cache: self.cache?,
            retain_blobs: self.retain_blobs?,
            cache_worktrees: self.cache_worktrees?,
            cache_max_gb: self.cache_max_gb?,
            cache_entries_max_gb: self.cache_entries_max_gb?,
        })
    }

    fn with_saved_defaults(self, saved: &crate::config::Config) -> crate::config::Config {
        crate::config::Config {
            slots: self.slots,
            accept_remote_jobs: self.accepting,
            local_slots: self.local_slots.unwrap_or(saved.local_slots),
            build_mode: self.build_mode.or(saved.build_mode),
            proc_macro_policy: self.proc_macro_policy.unwrap_or(saved.proc_macro_policy),
            cache: self.cache.unwrap_or(saved.cache),
            retain_blobs: self.retain_blobs.unwrap_or(saved.retain_blobs),
            cache_worktrees: self.cache_worktrees.unwrap_or(saved.cache_worktrees),
            cache_max_gb: self.cache_max_gb.unwrap_or(saved.cache_max_gb),
            cache_entries_max_gb: self
                .cache_entries_max_gb
                .unwrap_or(saved.cache_entries_max_gb),
            ..saved.clone()
        }
    }
}

pub(super) fn instance(counters: &[(String, u64)]) -> Option<u64> {
    counter(counters, "timing.instance")
}

fn flag(counters: &[(String, u64)], key: &str) -> Option<bool> {
    match counter(counters, key) {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    }
}

pub fn counter(counters: &[(String, u64)], key: &str) -> Option<u64> {
    counters
        .iter()
        .find_map(|(name, value)| (name == key).then_some(*value))
}
pub fn farm_host(counters: &[(String, u64)], peer: Option<crate::proto::NodeId>) -> Option<bool> {
    match peer {
        Some(peer) => flag(counters, &format!("farm_host.{}", peer.to_hex())),
        None => flag(counters, "farm_host"),
    }
}

/// Node ownership can outlast readiness. Activity is absent if it cannot be read.
pub struct Observation {
    pub lock_held: bool,
    pub status: Option<StatusReply>,
    pub jobs: Option<Vec<crate::proto::JobActivity>>,
}

pub fn observe(data_dir: &Path) -> Observation {
    let mut client = IpcStatusClient::new();
    let (status, jobs) = runtime()
        .ok()
        .map(|rt| {
            rt.block_on(async {
                let status = client.query(data_dir).await;
                let jobs = if status.is_some() {
                    client.activity(data_dir).await
                } else {
                    None
                };
                (status, jobs)
            })
        })
        .unwrap_or_default();
    Observation {
        lock_held: crate::daemon::node_running(data_dir),
        status,
        jobs,
    }
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}
pub fn query_status(data_dir: &Path) -> Option<StatusReply> {
    runtime()
        .ok()?
        .block_on(IpcStatusClient::new().query(data_dir))
}
pub fn query_activity(data_dir: &Path) -> Option<Vec<crate::proto::JobActivity>> {
    runtime()
        .ok()?
        .block_on(IpcStatusClient::new().activity(data_dir))
}

/// Persistent IPC client for `--watch`: keeps one authenticated connection open
/// across ticks and reconnects automatically if the node restarts or goes away.
pub struct IpcStatusClient {
    observer: ipc::Observer,
}

impl IpcStatusClient {
    pub fn new() -> Self {
        Self {
            observer: ipc::Observer::default(),
        }
    }

    pub async fn query(&mut self, data_dir: &Path) -> Option<StatusReply> {
        match self.observer.status(data_dir).await? {
            Message::FarmStatus {
                local,
                peers,
                counters,
            } => Some(StatusReply {
                local,
                peers,
                counters,
            }),
            _ => None,
        }
    }
    pub async fn activity(&mut self, data_dir: &Path) -> Option<Vec<crate::proto::JobActivity>> {
        match self.observer.activity(data_dir).await? {
            Message::RecentActivity { jobs } => Some(jobs),
            _ => None,
        }
    }
}

impl Default for IpcStatusClient {
    fn default() -> Self {
        Self::new()
    }
}

/// Result of one poll in [`watch_loop`].
pub struct WatchSample {
    pub reply: Option<StatusReply>,
    pub unresponsive: Option<String>,
    pub now_unix: u64,
}

/// Source of live status samples for [`watch_loop`].
pub trait WatchSource {
    fn poll(&mut self) -> impl Future<Output = WatchSample>;
}

/// Real IPC-backed [`WatchSource`] that keeps one authenticated connection open.
pub struct IpcWatchSource {
    data_dir: std::path::PathBuf,
    client: IpcStatusClient,
}

impl IpcWatchSource {
    pub fn new(data_dir: std::path::PathBuf) -> Self {
        Self {
            data_dir,
            client: IpcStatusClient::new(),
        }
    }
}

impl WatchSource for IpcWatchSource {
    async fn poll(&mut self) -> WatchSample {
        let now_unix = crate::node::unix_now();
        let unresponsive = unresponsive_note(ipc::unresponsive_until(&self.data_dir), now_unix);
        let reply = self.client.query(&self.data_dir).await;
        WatchSample {
            reply,
            unresponsive,
            now_unix,
        }
    }
}
