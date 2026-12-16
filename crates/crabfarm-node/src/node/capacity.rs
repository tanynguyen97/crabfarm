//! Resizable admission permits. The caller serializes local waiters in FIFO order.
use super::lock;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

pub(crate) struct Capacity {
    state: Mutex<State>,
    changed: Notify,
}

struct State {
    limit: u32,
    held: u32,
}

impl Capacity {
    pub(crate) fn new(limit: u32) -> Self {
        Self {
            state: Mutex::new(State { limit, held: 0 }),
            changed: Notify::new(),
        }
    }

    pub(crate) fn resize(&self, limit: u32) {
        lock(&self.state).limit = limit;
        self.changed.notify_waiters();
    }

    pub(crate) fn available_permits(&self) -> u32 {
        let state = lock(&self.state);
        state.limit.saturating_sub(state.held)
    }

    pub(crate) fn try_acquire(self: &Arc<Self>) -> Option<CapacityPermit> {
        let mut state = lock(&self.state);
        if state.held >= state.limit {
            return None;
        }
        state.held += 1;
        Some(CapacityPermit(self.clone()))
    }

    pub(crate) async fn wait_until_available(&self) {
        loop {
            // Register before checking availability so a release or resize
            // between the check and await can't be missed.
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.available_permits() > 0 {
                return;
            }
            changed.await;
        }
    }
}

pub(crate) struct CapacityPermit(Arc<Capacity>);
impl std::fmt::Debug for CapacityPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CapacityPermit")
    }
}
impl Drop for CapacityPermit {
    fn drop(&mut self) {
        lock(&self.0.state).held -= 1;
        self.0.changed.notify_waiters();
    }
}
