//! Node-owned asynchronous and blocking work. Shutdown closes admission first.
use std::future::Future;
use std::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub(crate) struct Tasks {
    tracker: TaskTracker,
    admission: Mutex<bool>,
    cancel: CancellationToken,
}

impl Tasks {
    pub(crate) fn new(cancel: CancellationToken) -> Self {
        Self {
            tracker: TaskTracker::new(),
            admission: Mutex::new(true),
            cancel,
        }
    }

    pub(crate) fn spawn<F>(&self, future: F) -> JoinHandle<Option<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let open = crate::node::lock(&self.admission);
        let cancel = self.cancel.clone();
        let admitted = *open && !cancel.is_cancelled();
        self.tracker.spawn(async move {
            if !admitted {
                return None;
            }
            tokio::select! { biased; _ = cancel.cancelled() => None, value = future => Some(value) }
        })
    }

    pub(crate) fn blocking<F, T>(&self, work: F) -> JoinHandle<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        // Blocking work cannot safely be aborted once started. Keep it tracked
        // through completion, including when its async caller is cancelled.
        let open = crate::node::lock(&self.admission);
        if !*open || self.cancel.is_cancelled() {
            let rejected = tokio::spawn(std::future::pending::<T>());
            rejected.abort();
            return rejected;
        }
        self.tracker.spawn_blocking(work)
    }

    /// Process-owning futures observe their child cancellation token and finish
    /// killing/reaping children rather than being dropped at shutdown.
    pub(crate) fn cooperative<F>(&self, future: F) -> JoinHandle<Option<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let open = crate::node::lock(&self.admission);
        let admitted = *open && !self.cancel.is_cancelled();
        self.tracker
            .spawn(async move { if admitted { Some(future.await) } else { None } })
    }

    pub(crate) async fn finish(&self) {
        {
            let mut open = crate::node::lock(&self.admission);
            *open = false;
            self.tracker.close();
        }
        self.cancel.cancel();
        self.tracker.wait().await;
    }
}

#[cfg(test)]
mod tests;
