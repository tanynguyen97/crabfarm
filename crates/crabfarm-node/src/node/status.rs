//! Node counters, status snapshots and serving-slot accounting.

use super::{Node, lock};
use crate::proto::{LocalReason, PeerInfo, Status};
use std::sync::Arc;
use std::sync::atomic::Ordering;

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
        let mut v: Vec<(String, u64)> = lock(&self.counters)
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        let settings = self.settings();
        v.push(("input_reuse_supported".into(), 1));
        v.push(("timing.instance".into(), self.instance));
        v.push(("local_slots".into(), u64::from(settings.local_slots)));
        v.push(("build_mode".into(), settings.build_mode as u64));
        v.push(("cache_enabled".into(), u64::from(self.cache_enabled())));
        v.push((
            "proc_macro_strict".into(),
            u64::from(settings.proc_macro_policy == crate::config::ProcMacroPolicy::Strict),
        ));
        v.push(("cache_configured".into(), u64::from(settings.cache)));
        v.push((
            "cache_worktrees".into(),
            u64::from(settings.cache_worktrees),
        ));
        v.push(("retain_blobs".into(), u64::from(settings.retain_blobs)));
        v.push(("cache_max_gb".into(), settings.cache_max_gb));
        v.push(("cache_entries_max_gb".into(), settings.cache_entries_max_gb));
        v.push((
            "running_local".into(),
            self.running_local.load(Ordering::Relaxed) as u64,
        ));
        v.push((
            "running_remote".into(),
            self.running_remote.load(Ordering::Relaxed) as u64,
        ));
        v.push(("farm_host".into(), u64::from(self.id.ca_key_der.is_some())));
        for (id, p) in lock(&self.peers).iter() {
            if p.conns > 0
                && let Some(host) = p.farm_host
            {
                v.push((format!("farm_host.{}", id.to_hex()), u64::from(host)));
            }
            v.push((format!("reach.{}", id.to_hex()), p.reach.code()));
        }
        v
    }

    // -------------------------------------------------------------- status

    pub fn own_status(&self) -> Status {
        let list = self.toolchains.list();
        let settings = self.settings();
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

    /// Take one serving slot, or `None` when full. The guard frees it.
    pub fn reserve_slot(self: &Arc<Self>) -> Option<SlotGuard> {
        loop {
            let settings = lock(&self.live_settings);
            let cur = self.serving.load(Ordering::SeqCst);
            if !settings.accept_remote_jobs || cur >= settings.slots {
                return None;
            }
            if self
                .serving
                .compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                drop(settings);
                self.status_changed();
                return Some(SlotGuard(self.clone()));
            }
        }
    }

    pub fn peer_infos_for_status(&self) -> Vec<(PeerInfo, Option<Status>)> {
        let mut v: Vec<(PeerInfo, Option<Status>)> = lock(&self.peers)
            .values()
            .map(|p| {
                (
                    p.info.clone(),
                    if p.conns > 0 { p.status.clone() } else { None },
                )
            })
            .collect();
        v.sort_by(|a, b| a.0.node_name.cmp(&b.0.node_name));
        v
    }
}

/// Frees one serving slot when dropped.
pub struct SlotGuard(pub(super) Arc<Node>);

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.0.serving.fetch_sub(1, Ordering::SeqCst);
        self.0.status_changed();
    }
}
