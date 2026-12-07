//! Authenticated local IPC client for optional directed machine diagnostics.
use crate::{
    ipc,
    proto::{MachineTestOutcome, Message, NodeId},
};
use std::{path::Path, time::Duration};

/// A transport failure is distinct from a node reporting an unsupported test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservationError {
    Unavailable,
    TimedOut,
}

pub fn observe(
    data_dir: &Path,
    peer: NodeId,
    reverse: bool,
) -> Result<(MachineTestOutcome, u64), ObservationError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ObservationError::Unavailable)?
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(100), async {
                let mut conn = ipc::connect(data_dir).await.ok()?;
                conn.send(&Message::RunMachineTest { peer, reverse })
                    .await
                    .ok()?;
                match conn.recv().await.ok()?? {
                    Message::MachineTestResult {
                        outcome,
                        elapsed_ms,
                    } => Some((outcome, elapsed_ms)),
                    _ => None,
                }
            })
            .await
            .map_err(|_| ObservationError::TimedOut)?
            .ok_or(ObservationError::Unavailable)
        })
}

/// Compatibility helper for existing consumers of the outcome tuple.
pub fn run(data_dir: &Path, peer: NodeId, reverse: bool) -> (MachineTestOutcome, u64) {
    let started = std::time::Instant::now();
    observe(data_dir, peer, reverse).unwrap_or_else(|error| match error {
        ObservationError::Unavailable => (MachineTestOutcome::Unsupported, 0),
        ObservationError::TimedOut => (
            MachineTestOutcome::TimedOut,
            started.elapsed().as_millis() as u64,
        ),
    })
}
