//! Filter polling before it reaches iced: unchanged messages still cause redraws.
use std::{
    hash::{Hash, Hasher},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[derive(Clone)]
pub(super) struct Gate {
    pub deadline: Arc<Mutex<Option<Instant>>>,
    pub worker: Arc<AtomicBool>,
    pub tray: Arc<AtomicBool>,
    pub instance: Option<Arc<crabfarm::ui::Instance>>,
}

impl Hash for Gate {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.deadline).hash(state);
    }
}

impl Gate {
    pub fn due(&self, now: Instant) -> bool {
        self.instance
            .as_ref()
            .is_some_and(|i| i.open_requested() || i.quit_requested())
            || self.worker.load(Ordering::Acquire)
            || self.tray.load(Ordering::Acquire)
            || self
                .deadline
                .lock()
                .is_ok_and(|d| d.is_some_and(|at| now >= at))
    }
}

#[cfg(test)]
mod tests;
