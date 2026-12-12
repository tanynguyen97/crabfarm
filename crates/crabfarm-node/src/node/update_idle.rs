//! Admission and continuous inactivity for safe automatic updates.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

struct State {
    active: usize,
    idle_since: Instant,
}

pub(crate) struct UpdateIdle(Mutex<State>);
pub(crate) struct Work(Arc<UpdateIdle>);

impl UpdateIdle {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(State {
            active: 0,
            idle_since: Instant::now(),
        }))
    }

    pub(crate) fn admit(self: &Arc<Self>, shutdown: &CancellationToken) -> Option<Work> {
        let mut state = super::lock(&self.0);
        if shutdown.is_cancelled() {
            return None;
        }
        state.active += 1;
        Some(Work(self.clone()))
    }

    pub(crate) fn idle_seconds(&self) -> u64 {
        let state = super::lock(&self.0);
        if state.active == 0 {
            state.idle_since.elapsed().as_secs()
        } else {
            0
        }
    }

    pub(crate) fn stop_if_idle(&self, shutdown: &CancellationToken, minimum: Duration) -> bool {
        let state = super::lock(&self.0);
        if shutdown.is_cancelled() || state.active != 0 || state.idle_since.elapsed() < minimum {
            return false;
        }
        // Admission checks this same mutex, so no job can be accepted between
        // this check and cancellation.
        shutdown.cancel();
        true
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let mut state = super::lock(&self.0.0);
        state.active -= 1;
        if state.active == 0 {
            state.idle_since = Instant::now();
        }
    }
}

#[cfg(test)]
#[path = "update_idle/tests.rs"]
mod tests;
