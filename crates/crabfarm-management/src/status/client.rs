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
