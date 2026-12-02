//! Nonblocking UI transport; the injected handler runs on one background thread.
use crate::backend::{Reply, Request};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};

pub(crate) enum Failure {
    Snapshot,
    Operation,
    JoinFarm,
}

pub(crate) type WorkerReply = Result<Reply, Failure>;

pub(crate) struct Worker {
    sender: SyncSender<Request>,
    receiver: Receiver<WorkerReply>,
}

impl Worker {
    pub fn spawn(
        mut execute: impl FnMut(Request) -> anyhow::Result<Reply> + Send + 'static,
    ) -> Self {
        let (sender, requests) = mpsc::sync_channel(1);
        let (results, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(request) = requests.recv() {
                let failure = if matches!(request, Request::Snapshot) {
                    Failure::Snapshot
                } else if matches!(request, Request::JoinFarm { .. }) {
                    Failure::JoinFarm
                } else {
                    Failure::Operation
                };
                // Arbitrary errors may contain paths or secrets: never log/render them.
                if results.send(execute(request).map_err(|_| failure)).is_err() {
                    break;
                }
            }
        });
        Self { sender, receiver }
    }

    pub fn try_send(&self, request: Request) -> Result<(), TrySendError<Request>> {
        self.sender.try_send(request)
    }

    pub fn try_recv(&self) -> Result<WorkerReply, TryRecvError> {
        self.receiver.try_recv()
    }

    /// Isolated transport with no thread, filesystem, IPC, node or startup access.
    #[cfg(test)]
    pub fn for_test() -> (Self, Receiver<Request>, mpsc::Sender<WorkerReply>) {
        let (sender, requests) = mpsc::sync_channel(1);
        let (replies, receiver) = mpsc::channel();
        (Self { sender, receiver }, requests, replies)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn handler_is_injected_and_arbitrary_errors_are_classified_not_exposed() {
        let worker = Worker::spawn(|_| anyhow::bail!("fixture-only private error"));
        for (request, snapshot) in [(Request::Snapshot, true), (Request::Diagnostics, false)] {
            assert!(worker.try_send(request).is_ok());
            let reply = worker
                .receiver
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            assert!(matches!(
                (reply, snapshot),
                (Err(Failure::Snapshot), true) | (Err(Failure::Operation), false)
            ));
        }
    }

    #[test]
    fn transport_reports_queue_full_and_disconnect_without_blocking() {
        let (worker, requests, _replies) = Worker::for_test();
        assert!(worker.try_send(Request::Snapshot).is_ok());
        assert!(matches!(
            worker.try_send(Request::Cache),
            Err(TrySendError::Full(_))
        ));
        drop(requests);
        assert!(matches!(
            worker.try_send(Request::Cache),
            Err(TrySendError::Disconnected(_))
        ));
    }
}
