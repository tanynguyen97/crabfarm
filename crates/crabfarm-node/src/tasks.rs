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
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_waits_for_cancelled_callers_blocking_mutation() {
        let tasks = Tasks::new(CancellationToken::new());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let blocking = tasks.blocking(move || {
            let _ = started_tx.send(());
            release_rx.recv().unwrap();
        });
        started_rx.await.unwrap();
        drop(blocking); // The original caller no longer owns a join handle.
        let finish = tasks.finish();
        tokio::pin!(finish);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut finish)
                .await
                .is_err()
        );
        release_tx.send(()).unwrap();
        finish.await;
        assert!(tasks.blocking(|| ()).await.unwrap_err().is_cancelled());
    }
    #[tokio::test]
    async fn shutdown_drops_async_work_and_waits_for_blocking_work() {
        let tasks = Tasks::new(CancellationToken::new());
        let (tx, rx) = std::sync::mpsc::channel();
        let blocking = tasks.blocking(move || rx.recv().unwrap());
        let pending = tasks.spawn(std::future::pending::<()>());
        tx.send(7).unwrap();
        tasks.finish().await;
        assert_eq!(blocking.await.unwrap(), 7);
        assert!(pending.await.unwrap().is_none());
        assert!(tasks.spawn(async { 1 }).await.unwrap().is_none());
    }
}
