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
    pub fn effective_settings(&self, saved: &crate::config::Config) -> crate::config::Config {
        let mut effective = saved.clone();
        effective.slots = self.local.slots_total;
        effective.accept_remote_jobs = self.local.accepting;
        if let Some(value) = self
            .counter("local_slots")
            .and_then(|v| u32::try_from(v).ok())
        {
            effective.local_slots = value;
        }
        if let Some(mode) = self
            .counter("build_mode")
            .and_then(crate::config::BuildMode::from_code)
        {
            effective.build_mode = Some(mode);
        }
        if let Some(strict) = self.counter("proc_macro_strict") {
            effective.proc_macro_policy = if strict == 1 {
                crate::config::ProcMacroPolicy::Strict
            } else {
                crate::config::ProcMacroPolicy::Sandbox
            };
        }
        for (key, apply) in [
            (
                "cache_configured",
                (|c: &mut crate::config::Config, v| c.cache = v != 0)
                    as fn(&mut crate::config::Config, u64),
            ),
            ("cache_worktrees", |c, v| c.cache_worktrees = v != 0),
            ("retain_blobs", |c, v| c.retain_blobs = v != 0),
            ("cache_max_gb", |c, v| c.cache_max_gb = v),
            ("cache_entries_max_gb", |c, v| c.cache_entries_max_gb = v),
        ] {
            if let Some(value) = self.counter(key) {
                apply(&mut effective, value);
            }
        }
        effective
    }
}

pub fn counter(counters: &[(String, u64)], key: &str) -> Option<u64> {
    counters
        .iter()
        .find_map(|(name, value)| (name == key).then_some(*value))
}
pub fn farm_host(counters: &[(String, u64)], peer: Option<crate::proto::NodeId>) -> Option<bool> {
    match peer {
        Some(peer) => counter(counters, &format!("farm_host.{}", peer.to_hex())),
        None => counter(counters, "farm_host"),
    }
    .map(|value| value != 0)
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
