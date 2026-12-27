//! Nonblocking UI transport; the injected handler runs on one background thread.
use crate::backend::{Reply, Request};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(crate) enum Failure {
    Snapshot,
    MachineTest,
    RepositoryTest,
    RepositoryTestIssue(&'static str),
    LoadAppearance,
    SaveAppearance,
    Operation,
    RoutingStatus,
    RouteEnable,
    Maintenance,
    Diagnostics,
    JoinFarm,
    CacheLocation,
}

pub(crate) type WorkerReply = Result<Reply, Failure>;

pub(crate) struct Worker {
    sender: SyncSender<Request>,
    receiver: Receiver<WorkerReply>,
    ready: Arc<AtomicBool>,
}

impl Worker {
    pub fn spawn(
        mut execute: impl FnMut(Request) -> anyhow::Result<Reply> + Send + 'static,
    ) -> Self {
        let (sender, requests) = mpsc::sync_channel(1);
        let (results, receiver) = mpsc::channel();
        let ready = Arc::new(AtomicBool::new(false));
        let signal = ready.clone();
        std::thread::spawn(move || {
            struct SignalOnExit {
                ready: Arc<AtomicBool>,
                results: Option<mpsc::Sender<WorkerReply>>,
            }
            impl Drop for SignalOnExit {
                fn drop(&mut self) {
                    // Publish disconnect only after the channel is disconnected.
                    drop(self.results.take());
                    self.ready.store(true, Ordering::Release);
                }
            }
            let exit = SignalOnExit {
                ready: signal.clone(),
                results: Some(results),
            };
            while let Ok(request) = requests.recv() {
                let failure = if matches!(request, Request::Snapshot | Request::ActivitySnapshot) {
                    Failure::Snapshot
                } else if matches!(request, Request::MachineTest { .. }) {
                    Failure::MachineTest
                } else if matches!(request, Request::RepositoryTest { .. }) {
                    Failure::RepositoryTest
                } else if matches!(request, Request::RouteStatus(_)) {
                    Failure::RoutingStatus
                } else if matches!(request, Request::RouteEnable { .. }) {
                    Failure::RouteEnable
                } else if matches!(request, Request::LoadAppearance) {
                    Failure::LoadAppearance
                } else if matches!(request, Request::SaveAppearance(_)) {
                    Failure::SaveAppearance
                } else if matches!(request, Request::Maintenance(_)) {
                    Failure::Maintenance
                } else if matches!(request, Request::Diagnostics(_)) {
                    Failure::Diagnostics
                } else if matches!(request, Request::JoinFarm { .. }) {
                    Failure::JoinFarm
                } else if matches!(request, Request::ChangeCache { .. }) {
                    Failure::CacheLocation
                } else {
                    Failure::Operation
                };
                // Arbitrary errors may contain paths or secrets: never log/render them.
                if exit
                    .results
                    .as_ref()
                    .expect("live worker sender")
                    .send(execute(request).map_err(|error| {
                        if matches!(failure, Failure::RepositoryTest)
                            && let Some(reason) =
                                error.downcast_ref::<crabfarm::repositories::ProbeIssue>()
                        {
                            return Failure::RepositoryTestIssue(reason.message());
                        }
                        failure
                    }))
                    .is_err()
                {
                    break;
                }
                signal.store(true, Ordering::Release);
            }
        });
        Self {
            sender,
            receiver,
            ready,
        }
    }

    pub fn try_send(&self, request: Request) -> Result<(), TrySendError<()>> {
        self.sender.try_send(request).map_err(|error| match error {
            TrySendError::Full(_) => TrySendError::Full(()),
            TrySendError::Disconnected(_) => TrySendError::Disconnected(()),
        })
    }

    pub fn try_recv(&self) -> Result<WorkerReply, TryRecvError> {
        // Clear before checking the channel, so a concurrent send cannot be lost.
        self.ready.store(false, Ordering::Release);
        self.receiver.try_recv()
    }

    pub fn wake_signal(&self) -> Arc<AtomicBool> {
        self.ready.clone()
    }

    /// Isolated transport with no thread, filesystem, IPC, node or startup access.
    #[cfg(test)]
    pub fn for_test() -> (Self, Receiver<Request>, mpsc::Sender<WorkerReply>) {
        let (sender, requests) = mpsc::sync_channel(1);
        let (replies, receiver) = mpsc::channel();
        (
            Self {
                sender,
                receiver,
                ready: Arc::new(AtomicBool::new(false)),
            },
            requests,
            replies,
        )
    }
}

#[cfg(test)]
mod tests;
