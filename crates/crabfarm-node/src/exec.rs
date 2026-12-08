//! Package C. Run one job on the executing peer (DESIGN section 9).
//!
//! Transport-agnostic: the caller (node, package D) moves frames; this module
//! materializes the sandbox, runs rustc under the node jobserver, and emits
//! [`ExecEvent`]s in the order the submitter must apply them.

use crate::cas::BlobStore;
use crate::proto::{BlobHash, ClientPath, JobSpec, NodeId};
use anyhow::Context;
use std::path::PathBuf;

/// Node-wide jobserver shared by all rustc processes on this peer.
pub struct NodeJobserver {
    client: std::sync::Mutex<jobserver::Client>,
}

impl NodeJobserver {
    pub fn resize(&self, slots: u32) -> anyhow::Result<()> {
        let client = jobserver::Client::new(slots.max(1) as usize).context("resize jobserver")?;
        *crate::node::lock(&self.client) = client;
        Ok(())
    }
    /// Keep the selected jobserver alive through spawn and process completion.
    pub fn snapshot(&self) -> jobserver::Client {
        crate::node::lock(&self.client).clone()
    }

    pub fn new(slots: u32) -> anyhow::Result<NodeJobserver> {
        let client = jobserver::Client::new(slots.max(1) as usize).context("create jobserver")?;
        Ok(NodeJobserver {
            client: std::sync::Mutex::new(client),
        })
    }
}

/// Events for the submitter, in order.
#[derive(Debug)]
pub enum ExecEvent {
    Started,
    Timing {
        stage: crate::proto::TimingStage,
        elapsed_ms: u64,
    },
    /// Already rewritten to client paths.
    Stderr(String),
    Stdout(String),
    /// A produced file: the plaintext is stored in the blob store under the
    /// submitter's key (unless `spec.no_retain`) and also returned here.
    /// `.d` files are already rewritten. For an artifact notification line
    /// the `Output` is emitted BEFORE the corresponding `Stderr` line.
    Output {
        path: ClientPath,
        hash: BlobHash,
        data: Vec<u8>,
    },
    /// The output `path` contains this peer's sandbox path (CF-10). Sent once,
    /// instead of that output; the job is stopped right after and no `Exit` follows.
    Tainted(ClientPath),
    Exit(i32),
}

/// Why `run` ended without an `Exit` event. Carried inside the `anyhow` error
/// so the node can tell a deadline or a cancel from an infrastructure failure
/// (`err.downcast_ref::<ExecAborted>()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ExecAborted {
    #[error("job timed out")]
    Timeout,
    #[error("job cancelled")]
    Cancelled,
    /// An output embeds the sandbox path; `ExecEvent::Tainted` was sent.
    #[error("output embeds the sandbox path")]
    Tainted,
}

pub struct ExecContext<'a> {
    pub cleanup: &'a crate::cleanup::Cleanup,
    /// `<data>/jobs`
    pub jobs_dir: PathBuf,
    pub store: &'a BlobStore,
    pub jobserver: &'a NodeJobserver,
    /// Submitter node id and blob key (for reading inputs and storing outputs).
    pub owner: NodeId,
    pub key: [u8; 32],
    pub timeout: std::time::Duration,
    /// Config `accept_env` of this node (CF-19).
    pub accept_env: &'a [String],
    /// Config `accept_build_env` of this node (CF-25).
    pub accept_build_env: bool,
}

/// Inputs from `spec.inputs` that are not in the store for `owner`.
pub fn missing_inputs(ctx: &ExecContext, spec: &JobSpec) -> Vec<BlobHash> {
    let mut seen = std::collections::HashSet::new();
    spec.inputs
        .iter()
        .filter(|i| !ctx.store.has(ctx.owner, &i.hash))
        .filter(|i| seen.insert(i.hash))
        .map(|i| i.hash)
        .collect()
}

// Use a blocking section on the production multithread runtime while leaving
// the execution scope (including pins and cleanup) in ownership of the caller.
fn blocking_io<T>(work: impl FnOnce() -> T) -> T {
    if tokio::runtime::Handle::current().runtime_flavor()
        == tokio::runtime::RuntimeFlavor::MultiThread
    {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}

mod command;
mod outputs;
mod portable;
mod process;
mod sandbox;

pub(crate) use portable::CrossStyleRefusal;
pub use process::run;
pub use sandbox::{sweep_jobs, sweep_jobs_with_cleanup, validate_spec};

#[cfg(test)]
use crate::{
    paths::SandboxMap,
    proto::{Arg, EnvValue, JobId},
    toolchain::Installed,
};
#[cfg(test)]
use command::{dylib_install_name_args, is_build_var, render_job_args};
#[cfg(test)]
use outputs::{Line, contains_bytes, sandbox_needles, scan_exempt, spawn_reader};
#[cfg(all(test, windows))]
use sandbox::retry_remove;
#[cfg(test)]
use sandbox::{job_hex, sandbox_case_insensitive, validate_paths};
#[cfg(test)]
use std::{path::Path, process::Stdio};
#[cfg(test)]
use tokio::sync::mpsc;
#[cfg(test)]
mod tests;
