//! Watch baselines, restart detection, deltas and traffic rates.

use super::counter;
use crate::proto::{NodeId, Status};
use std::time::Instant;

/// Monotonic counters captured at one tick for computing session deltas and rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WatchSnapshot {
    node_id: NodeId,
    instance: Option<u64>,
    remote_ok: u64,
    remote_failed: u64,
    local_total: u64,
    early_notices: u64,
    cache_hit_local: u64,
    cache_hit_farm: u64,
    cache_miss: u64,
    cache_bytes_saved: u64,
    cache_stored: u64,
    cache_served: u64,
    input_bytes_reused: u64,
    input_jobs_reused: u64,
    bytes_up: u64,
    bytes_down: u64,
    served: u64,
}

impl WatchSnapshot {
    fn from_reply(local: &Status, counters: &[(String, u64)]) -> Self {
        let local_total: u64 = counters
            .iter()
            .filter(|(k, _)| k.starts_with("local."))
            .map(|(_, v)| *v)
            .sum();
        Self {
            node_id: local.node_id,
            instance: super::client::instance(counters),
            remote_ok: counter(counters, "remote_ok"),
            remote_failed: counter(counters, "remote_failed")
                + counter(counters, "remote_exit_nonzero"),
            local_total,
            early_notices: counter(counters, "early_notices"),
            cache_hit_local: counter(counters, "cache_hit_local"),
            cache_hit_farm: counter(counters, "cache_hit_farm"),
            cache_miss: counter(counters, "cache_miss"),
            cache_bytes_saved: counter(counters, "cache_bytes_saved"),
            cache_stored: counter(counters, "cache_stored"),
            cache_served: counter(counters, "cache_served"),
            input_bytes_reused: counter(counters, "input_bytes_reused"),
            input_jobs_reused: counter(counters, "input_jobs_reused"),
            bytes_up: counter(counters, "bytes_up"),
            bytes_down: counter(counters, "bytes_down"),
            served: counter(counters, "served"),
        }
    }

    fn zeros(node_id: NodeId, instance: Option<u64>) -> Self {
        Self {
            node_id,
            instance,
            remote_ok: 0,
            remote_failed: 0,
            local_total: 0,
            early_notices: 0,
            cache_hit_local: 0,
            cache_hit_farm: 0,
            cache_miss: 0,
            cache_bytes_saved: 0,
            cache_stored: 0,
            cache_served: 0,
            input_bytes_reused: 0,
            input_jobs_reused: 0,
            bytes_up: 0,
            bytes_down: 0,
            served: 0,
        }
    }

    /// True if any monotonic counter dropped or the node id changed (node restarted).
    fn reset_since(&self, earlier: &Self) -> bool {
        self.node_id != earlier.node_id
            || self
                .instance
                .zip(earlier.instance)
                .is_some_and(|(a, b)| a != b)
            || self.remote_ok < earlier.remote_ok
            || self.remote_failed < earlier.remote_failed
            || self.local_total < earlier.local_total
            || self.early_notices < earlier.early_notices
            || self.cache_hit_local < earlier.cache_hit_local
            || self.cache_hit_farm < earlier.cache_hit_farm
            || self.cache_miss < earlier.cache_miss
            || self.cache_bytes_saved < earlier.cache_bytes_saved
            || self.cache_stored < earlier.cache_stored
            || self.cache_served < earlier.cache_served
            || self.input_bytes_reused < earlier.input_bytes_reused
            || self.input_jobs_reused < earlier.input_jobs_reused
            || self.bytes_up < earlier.bytes_up
            || self.bytes_down < earlier.bytes_down
            || self.served < earlier.served
    }
}

/// Session deltas (since `--watch` started or node restarted) and live traffic rates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WatchDelta {
    pub remote_ok: u64,
    pub remote_failed: u64,
    pub local_total: u64,
    pub early_notices: u64,
    pub input_bytes_reused: u64,
    pub input_jobs_reused: u64,
    pub cache_hits: u64,
    pub cache_miss: u64,
    pub cache_bytes_saved: u64,
    pub served: u64,
    pub up_bps: f64,
    pub down_bps: f64,
    /// True when a node restart was detected since the watch started.
    pub node_restarted: bool,
}

/// Tracks watch session baseline and previous tick for deltas and rates.
#[derive(Default, Debug)]
pub struct WatchState {
    baseline: Option<WatchSnapshot>,
    prev: Option<(Instant, WatchSnapshot)>,
    restarted: bool,
}

impl WatchState {
    pub fn record(
        &mut self,
        local: &Status,
        counters: &[(String, u64)],
        at: Instant,
    ) -> WatchDelta {
        let cur = WatchSnapshot::from_reply(local, counters);
        let base = match self.baseline {
            None => {
                self.baseline = Some(cur);
                cur
            }
            Some(b)
                if cur.reset_since(&b)
                    || self
                        .prev
                        .as_ref()
                        .is_some_and(|(_, prev)| cur.reset_since(prev)) =>
            {
                // The node restarted: count all activity on the new node run.
                let zero = WatchSnapshot::zeros(cur.node_id, cur.instance);
                self.baseline = Some(zero);
                self.prev = None;
                self.restarted = true;
                zero
            }
            Some(b) => b,
        };

        let (up_bps, down_bps) = match self.prev {
            Some((prev_at, prev)) if !cur.reset_since(&prev) => {
                let dt = at.saturating_duration_since(prev_at).as_secs_f64();
                if dt >= 0.05 {
                    (
                        cur.bytes_up.saturating_sub(prev.bytes_up) as f64 / dt,
                        cur.bytes_down.saturating_sub(prev.bytes_down) as f64 / dt,
                    )
                } else {
                    (0.0, 0.0)
                }
            }
            _ => (0.0, 0.0),
        };
        self.prev = Some((at, cur));

        WatchDelta {
            remote_ok: cur.remote_ok.saturating_sub(base.remote_ok),
            remote_failed: cur.remote_failed.saturating_sub(base.remote_failed),
            local_total: cur.local_total.saturating_sub(base.local_total),
            early_notices: cur.early_notices.saturating_sub(base.early_notices),
            input_bytes_reused: cur
                .input_bytes_reused
                .saturating_sub(base.input_bytes_reused),
            input_jobs_reused: cur.input_jobs_reused.saturating_sub(base.input_jobs_reused),
            cache_hits: (cur.cache_hit_local + cur.cache_hit_farm)
                .saturating_sub(base.cache_hit_local + base.cache_hit_farm),
            cache_miss: cur.cache_miss.saturating_sub(base.cache_miss),
            cache_bytes_saved: cur.cache_bytes_saved.saturating_sub(base.cache_bytes_saved),
            served: cur.served.saturating_sub(base.served),
            up_bps,
            down_bps,
            node_restarted: self.restarted,
        }
    }

    /// Clear previous-tick state when the node connection is lost so reconnect
    /// does not compute a bogus rate over the offline gap.
    pub fn note_disconnected(&mut self) {
        self.prev = None;
    }
}
