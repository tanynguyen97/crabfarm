//! Machine-wide pressure sampling and paced FIFO local admission.
use crate::node::{Node, RuntimeSettings, lock};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const MAX_SAMPLE_AGE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub cpu_percent: f32,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub at: Instant,
}

#[derive(Default)]
pub(crate) struct Resources {
    pub sample: Mutex<Option<Sample>>,
    /// Held by only the head of the local queue, including while it waits.
    pub admission: tokio::sync::Mutex<()>,
    pub last_start: Mutex<Option<Instant>>,
}

/// Missing/stale telemetry degrades to one local compiler, never a burst or
/// an indefinite queue caused solely by an unsupported resource API.
pub(crate) fn allows(
    sample: Option<Sample>,
    active: u32,
    cfg: &RuntimeSettings,
    now: Instant,
) -> bool {
    let Some(sample) = sample.filter(|s| {
        now.saturating_duration_since(s.at) <= MAX_SAMPLE_AGE
            && s.total_bytes > 0
            && s.cpu_percent.is_finite()
            && (0.0..=100.0).contains(&s.cpu_percent)
            && s.available_bytes <= s.total_bytes
    }) else {
        return active == 0;
    };
    let reserve = cfg
        .adaptive_memory_reserve_mb
        .saturating_mul(1 << 20)
        .max(sample.total_bytes / 10);
    let per_job = cfg.adaptive_job_memory_mb.saturating_mul(1 << 20);
    sample.cpu_percent < f32::from(cfg.adaptive_cpu_percent)
        && sample.available_bytes >= reserve.saturating_add(per_job)
        && u64::from(active).saturating_add(1).saturating_mul(per_job)
            <= sample.total_bytes.saturating_sub(reserve)
}

impl Node {
    pub(crate) fn start_resource_monitor(self: &Arc<Self>) {
        let node = self.clone();
        // One tracked blocking worker; no process enumeration or per-job
        // collectors, and shutdown joins it before releasing node.lock.
        self.tasks.blocking(move || {
            let mut system = sysinfo::System::new();
            system.refresh_cpu_usage();
            while !node.shutdown.is_cancelled() {
                std::thread::sleep(SAMPLE_INTERVAL);
                system.refresh_cpu_usage();
                system.refresh_memory();
                *lock(&node.resources.sample) = Some(Sample {
                    cpu_percent: system.global_cpu_usage(),
                    total_bytes: system.total_memory(),
                    available_bytes: system.available_memory(),
                    at: Instant::now(),
                });
            }
        });
    }

    pub(crate) fn resources_allow_start(&self, settings: &RuntimeSettings, now: Instant) -> bool {
        if settings.build_mode != crate::config::BuildMode::Adaptive {
            return true;
        }
        let active = self
            .running_local
            .load(std::sync::atomic::Ordering::Relaxed)
            .saturating_add(self.serving.load(std::sync::atomic::Ordering::Relaxed));
        let paced = lock(&self.resources.last_start)
            .is_none_or(|last| now.saturating_duration_since(last) >= SAMPLE_INTERVAL);
        paced && allows(*lock(&self.resources.sample), active, settings, now)
    }
}

#[cfg(test)]
mod tests;
