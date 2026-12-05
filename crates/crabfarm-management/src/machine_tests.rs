//! Authenticated local IPC client for optional directed machine diagnostics.
use crate::{
    ipc,
    proto::{MachineTestOutcome, Message, NodeId},
};
use std::{path::Path, time::Duration};

pub fn run(data_dir: &Path, peer: NodeId, reverse: bool) -> (MachineTestOutcome, u64) {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()
        .and_then(|rt| {
            rt.block_on(async {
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
                .ok()
                .flatten()
            })
        });
    result.unwrap_or((MachineTestOutcome::Unsupported, 0))
}
