//! Node counters, status snapshots and serving-slot accounting.

use super::{Node, RuntimeSettings, lock};
use crate::proto::{LocalReason, Message, PeerInfo, Status};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::time::Instant;

const RUNNING_BUCKET: Duration = Duration::from_secs(3);
const RUNNING_HISTORY_MAX: usize = 60;

#[derive(Clone, Copy, Default)]
struct RunningCounts {
    local: u64,
    remote: u64,
    serving: u64,
}

pub(super) struct RunningHistory {
    current_start: Instant,
    buckets: VecDeque<RunningCounts>,
}

impl RunningHistory {
    pub(super) fn new() -> Self {
        let mut buckets = VecDeque::with_capacity(RUNNING_HISTORY_MAX);
        buckets.push_back(RunningCounts::default());
        Self {
            current_start: Instant::now(),
            buckets,
        }
    }

    fn advance(&mut self, live: RunningCounts) {
        let elapsed = Instant::now()
            .saturating_duration_since(self.current_start)
            .as_secs();
        let completed = elapsed / RUNNING_BUCKET.as_secs();
        if completed == 0 {
            return;
        }

        // Live counts held across every elapsed boundary since the last transition.
        let new_buckets = completed.min(RUNNING_HISTORY_MAX as u64) as usize;
        let evicted = (self.buckets.len() + new_buckets).saturating_sub(RUNNING_HISTORY_MAX);
        self.buckets.drain(..evicted);
        self.buckets.extend(std::iter::repeat_n(live, new_buckets));
        self.current_start += Duration::from_secs(completed * RUNNING_BUCKET.as_secs());
    }

    fn record_peak(&mut self, live: RunningCounts) {
        let current = self.buckets.back_mut().expect("current running bucket");
        current.local = current.local.max(live.local);
        current.remote = current.remote.max(live.remote);
        current.serving = current.serving.max(live.serving);
    }
}

impl Node {
    // ------------------------------------------------------------ counters

    pub fn count(&self, name: &str, by: u64) {
        *lock(&self.counters).entry(name.to_string()).or_insert(0) += by;
    }

    pub(crate) fn count_many(&self, values: &[(&str, u64)]) {
        let mut counters = lock(&self.counters);
        for (name, value) in values {
            *counters.entry((*name).to_string()).or_default() += value;
        }
    }

    pub fn count_local(&self, reason: LocalReason) {
        self.count(&format!("local.{reason:?}"), 1);
    }

    pub fn counters_snapshot(&self) -> Vec<(String, u64)> {
        self.counters_with(self.settings())
    }

    fn counters_with(&self, settings: RuntimeSettings) -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = lock(&self.counters)
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        v.push(("timing.instance".into(), self.instance));
        crabfarm_protocol::status::ReportedSettings {
            slots: settings.slots,
            accepting: settings.accept_remote_jobs,
            local_slots: Some(settings.local_slots),
            build_mode: Some(settings.build_mode),
            proc_macro_policy: Some(settings.proc_macro_policy),
            cache: Some(settings.cache),
            retain_blobs: Some(settings.retain_blobs),
            cache_worktrees: Some(settings.cache_worktrees),
            cache_max_gb: Some(settings.cache_max_gb),
            cache_entries_max_gb: Some(settings.cache_entries_max_gb),
            cache_max_age_days: Some(settings.cache_max_age_days),
            // Remote Build hosting was retired in milestone 1. Keep the
            // status key for older clients, but never advertise a capability
            // that the listener will admit.
            remote_build: Some(false),
        }
        .append_counters(&mut v);
        crabfarm_protocol::status::Capabilities {
            input_reuse: Some(true),
            cache_available: Some(
                settings.cache && settings.retain_blobs && self.cache_store().is_some(),
            ),
            farm_host: Some(self.id.ca_key_der.is_some()),
        }
        .append_counters(&mut v);
        v.push((
            "running_local".into(),
            self.running_local.load(Ordering::Relaxed) as u64,
        ));
        v.push((
            "running_remote".into(),
            self.running_remote.load(Ordering::Relaxed) as u64,
        ));
        let buckets = {
            let mut history = lock(&self.running_history);
            history.advance(self.running_counts());
            history.buckets.clone()
        };
        v.push((
            "update.idle_seconds".into(),
            self.update_idle.idle_seconds(),
        ));
        v.push(("running_history.count".into(), buckets.len() as u64));
        for (age, peak) in buckets.iter().rev().enumerate() {
            v.push((format!("running_history.{age}.local"), peak.local));
            v.push((format!("running_history.{age}.remote"), peak.remote));
            v.push((format!("running_history.{age}.serving"), peak.serving));
        }
        crabfarm_protocol::status::append_node_version(&mut v, None, env!("CARGO_PKG_VERSION"));
        self.peers.append_status_counters(&mut v);
        v
    }

    // -------------------------------------------------------------- status

    pub fn own_status(&self) -> Status {
        self.status_with(self.settings())
    }

    pub(crate) fn farm_status(&self) -> Message {
        let settings = self.settings();
        let mut counters = self.counters_with(settings);
        counters.push((
            crabfarm_protocol::status::ACTIVITY_REVISION.into(),
            lock(&self.activity).revision(),
        ));
        Message::FarmStatus {
            local: self.status_with(settings),
            peers: self.peer_infos_for_status(),
            counters,
        }
    }

    fn status_with(&self, settings: RuntimeSettings) -> Status {
        let list = self.toolchains.list();
        Status {
            node_id: self.id.node_id,
            node_name: self.id.node_name.clone(),
            host_triple: self.host_triple.clone(),
            slots_total: settings.slots,
            slots_busy: self.serving.load(Ordering::Relaxed),
            queue_len: self.queued_local.load(Ordering::Relaxed),
            speed: crate::scheduler::REFERENCE_SPEED,
            toolchains: list.iter().map(|t| t.id.clone()).collect(),
            targets: list.iter().map(|t| t.targets.clone()).collect(),
            accepting: settings.accept_remote_jobs,
        }
    }

    /// Tell every control connection to push a fresh status now.
    pub fn status_changed(&self) {
        self.status_tx.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub(super) fn is_busy(&self) -> bool {
        self.serving.load(Ordering::Relaxed) > 0
            || self.running_local.load(Ordering::Relaxed) > 0
            || self.running_remote.load(Ordering::Relaxed) > 0
    }

    fn running_counts(&self) -> RunningCounts {
        RunningCounts {
            local: self.running_local.load(Ordering::Relaxed) as u64,
            remote: self.running_remote.load(Ordering::Relaxed) as u64,
            serving: self.serving.load(Ordering::Relaxed) as u64,
        }
    }

    pub(crate) fn update_running(&self, remote: bool, started: bool) {
        let counter = if remote {
            &self.running_remote
        } else {
            &self.running_local
        };
        {
            let mut history = lock(&self.running_history);
            history.advance(self.running_counts());
            if started {
                counter.fetch_add(1, Ordering::Relaxed);
            } else {
                counter.fetch_sub(1, Ordering::Relaxed);
            }
            history.record_peak(self.running_counts());
        }
        self.status_changed();
    }

    /// Take one serving slot, or `None` when full. The guard frees it.
    pub fn reserve_slot(self: &Arc<Self>) -> Option<SlotGuard> {
        let work = self.update_idle.admit(&self.shutdown)?;
        {
            let settings = lock(&self.live_settings);
            let mut history = lock(&self.running_history);
            let cur = self.serving.load(Ordering::SeqCst);
            if !settings.accept_remote_jobs || cur >= settings.slots {
                return None;
            }
            history.advance(self.running_counts());
            self.serving.store(cur + 1, Ordering::SeqCst);
            history.record_peak(self.running_counts());
        }
        self.status_changed();
        Some(SlotGuard {
            node: self.clone(),
            _work: work,
        })
    }

    pub fn peer_infos_for_status(&self) -> Vec<(PeerInfo, Option<Status>)> {
        let mut v = self.peers.status_infos();
        v.sort_by(|a, b| a.0.node_name.cmp(&b.0.node_name));
        v
    }
}

/// Frees one serving slot when dropped.
pub struct SlotGuard {
    node: Arc<Node>,
    _work: super::update_idle::Work,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        {
            let mut history = lock(&self.node.running_history);
            history.advance(self.node.running_counts());
            self.node.serving.fetch_sub(1, Ordering::SeqCst);
        }
        self.node.status_changed();
    }
}
