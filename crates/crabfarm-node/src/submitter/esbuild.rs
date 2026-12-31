//! Submitter-side remote pinned esbuild offload and peer capability discovery (protocol 20).

use super::connection::OPEN_DEADLINE;
use super::{Liveness, PEER_FRAME_IDLE};
use crate::executor::{recv_blob_chunks, send_blob_chunks, validate_esbuild_spec};
use crate::link::Link;
use crate::node::{Node, lock};
use crate::proto::{
    EsbuildOutcome, EsbuildTaskSpec, JobActivity, JobDestination, JobState, LocalReason,
    MAX_ESBUILD_OUTPUT_BYTES, MAX_ESBUILD_SOURCE_BYTES, MAX_ESBUILD_STDERR_BYTES, Message, NodeId,
};
use anyhow::{Context, bail, ensure};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DISCOVER_TIMEOUT: Duration = Duration::from_secs(10);
const DISCOVER_RETRY: Duration = Duration::from_secs(30);
const MAX_ATTEMPTS: usize = 2;

enum RemoteAttempt {
    Done {
        outcome: EsbuildOutcome,
        stderr: String,
        output: Vec<u8>,
        worker_blake3: [u8; 32],
    },
    Retry,
}

fn push_stderr(buf: &mut String, line: &str) {
    if buf.len().saturating_add(line.len()).saturating_add(1) > MAX_ESBUILD_STDERR_BYTES {
        if !buf.ends_with("[diagnostics truncated]\n") {
            buf.push_str("[diagnostics truncated]\n");
        }
        return;
    }
    buf.push_str(line);
    buf.push('\n');
}

fn record_activity(
    node: &Node,
    spec: &EsbuildTaskSpec,
    repo_name: Option<String>,
    destination: JobDestination,
    state: JobState,
    local_reason: Option<LocalReason>,
    elapsed_ms: u64,
) {
    lock(&node.activity).push(JobActivity {
        job_id: spec.job_id,
        crate_name: crate::proto::log_safe(&format!("esbuild:{}", spec.sourcefile)),
        repo_name: crate::proto::sanitize_repo_name(repo_name),
        started_unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        elapsed_ms,
        destination: Some(destination),
        state,
        local_reason,
    });
}

impl Node {
    /// Discover verified pinned esbuild versions on a protocol >= 20 peer.
    pub(crate) fn start_esbuild_discovery(self: &Arc<Self>, peer: NodeId) {
        if !self
            .peers
            .begin_esbuild_query(peer, Instant::now(), DISCOVER_RETRY)
        {
            return;
        }
        let node = self.clone();
        self.tasks.spawn(async move {
            node.discover_esbuild_tools(peer).await;
        });
    }

    pub(crate) async fn discover_esbuild_tools(self: &Arc<Self>, peer: NodeId) {
        let deadline = tokio::time::Instant::now() + DISCOVER_TIMEOUT;
        let Some(mut link) = self.open_machine_info_link(peer, deadline).await else {
            return;
        };
        let tools = tokio::time::timeout_at(deadline, async {
            link.send(Message::QueryEsbuildTools).await.ok()?;
            match link.recv().await? {
                Message::EsbuildTools { tools }
                    if tools.len() <= crate::proto::MAX_ESBUILD_TOOLS =>
                {
                    Some(tools)
                }
                _ => None,
            }
        })
        .await
        .ok()
        .flatten();
        if let Some(tools) = tools {
            self.peers.set_esbuild_tools(peer, tools);
        }
    }

    /// Serve one `SubmitEsbuild` IPC session from the local `crabfarm js transform --farm` CLI.
    pub(super) async fn handle_esbuild_session(self: &Arc<Self>, link: &mut Link, first: Message) {
        let Message::SubmitEsbuild { spec, repo_name } = first else {
            return;
        };
        if let Err(error) = validate_esbuild_spec(&spec) {
            let _ = link
                .send(Message::Error {
                    message: format!("invalid esbuild request: {error:#}"),
                })
                .await;
            return;
        }
        let source = match recv_blob_chunks(
            link,
            spec.source_hash,
            spec.source_size,
            MAX_ESBUILD_SOURCE_BYTES,
        )
        .await
        {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = link
                    .send(Message::Error {
                        message: format!("failed to receive esbuild source: {error:#}"),
                    })
                    .await;
                return;
            }
        };

        let started = Instant::now();
        let candidates = self.peers.esbuild_candidates(&spec.version, Instant::now());
        if candidates.is_empty() {
            let reason = if self.peers.has_online_esbuild_peer(&spec.version) {
                LocalReason::PeersBusy
            } else {
                LocalReason::NoPeer
            };
            self.count("esbuild_local", 1);
            record_activity(
                self,
                &spec,
                repo_name,
                JobDestination::Local,
                JobState::Succeeded,
                Some(reason),
                started.elapsed().as_millis() as u64,
            );
            let _ = link.send(Message::RunLocal { reason }).await;
            return;
        }

        let live = Liveness::new();
        for peer in candidates.into_iter().take(MAX_ATTEMPTS) {
            let Some(_pending) = self.peers.reserve(peer) else {
                continue;
            };
            let attempt = self
                .try_remote_esbuild(peer, &spec, repo_name.clone(), &source, &live)
                .await;
            match attempt {
                Ok(RemoteAttempt::Done {
                    outcome,
                    stderr,
                    output,
                    worker_blake3,
                }) => {
                    let state = match &outcome {
                        EsbuildOutcome::Ok { .. } => {
                            self.count("esbuild_remote_ok", 1);
                            JobState::Succeeded
                        }
                        EsbuildOutcome::ToolFailed { .. } => {
                            self.count("esbuild_remote_failed", 1);
                            JobState::Failed
                        }
                    };
                    record_activity(
                        self,
                        &spec,
                        repo_name,
                        JobDestination::Remote(peer),
                        state,
                        None,
                        started.elapsed().as_millis() as u64,
                    );
                    let output_hash = match &outcome {
                        EsbuildOutcome::Ok { output_hash, .. } => Some(*output_hash),
                        EsbuildOutcome::ToolFailed { .. } => None,
                    };
                    if link
                        .send(Message::EsbuildDone {
                            outcome,
                            stderr,
                            remote_peer: Some(peer),
                            worker_blake3: Some(worker_blake3),
                        })
                        .await
                        .is_err()
                    {
                        return;
                    }
                    if let Some(hash) = output_hash {
                        let _ = send_blob_chunks(link, hash, &output).await;
                    }
                    return;
                }
                Ok(RemoteAttempt::Retry) => continue,
                Err(error) => {
                    tracing::debug!(peer = ?peer, "remote esbuild attempt failed: {error:#}");
                    continue;
                }
            }
        }

        self.count("esbuild_local", 1);
        record_activity(
            self,
            &spec,
            repo_name,
            JobDestination::Local,
            JobState::Succeeded,
            Some(LocalReason::RemoteFailed),
            started.elapsed().as_millis() as u64,
        );
        let _ = link
            .send(Message::RunLocal {
                reason: LocalReason::RemoteFailed,
            })
            .await;
    }

    async fn try_remote_esbuild(
        self: &Arc<Self>,
        peer: NodeId,
        spec: &EsbuildTaskSpec,
        repo_name: Option<String>,
        source: &[u8],
        live: &Liveness,
    ) -> anyhow::Result<RemoteAttempt> {
        let open_deadline = tokio::time::Instant::now() + OPEN_DEADLINE;
        let Some(mut remote) = self
            .open_job_link(peer, spec.job_id, live, open_deadline)
            .await
        else {
            return Ok(RemoteAttempt::Retry);
        };
        remote
            .send(Message::EsbuildRequest {
                spec: spec.clone(),
                repo_name,
            })
            .await
            .context("send EsbuildRequest")?;
        send_blob_chunks(&remote, spec.source_hash, source).await?;

        let mut stderr = String::new();
        let (outcome, worker_blake3) = loop {
            let msg = tokio::time::timeout(PEER_FRAME_IDLE, remote.recv())
                .await
                .context("peer went silent during esbuild transform")?;
            match msg {
                Some(Message::Started | Message::Keepalive) => continue,
                Some(Message::Stderr { line }) => push_stderr(&mut stderr, &line),
                Some(Message::EsbuildResult {
                    outcome,
                    worker_blake3,
                }) => break (outcome, worker_blake3),
                Some(Message::Error { message }) => bail!("peer rejected esbuild task: {message}"),
                Some(_) => bail!("unexpected frame from esbuild worker"),
                None => bail!("peer disconnected before sending EsbuildResult"),
            }
        };

        let output = match &outcome {
            EsbuildOutcome::Ok {
                output_hash,
                output_size,
            } => {
                ensure!(
                    *output_size <= MAX_ESBUILD_OUTPUT_BYTES as u64,
                    "worker output exceeds {MAX_ESBUILD_OUTPUT_BYTES} bytes"
                );
                recv_blob_chunks(
                    &mut remote,
                    *output_hash,
                    *output_size,
                    MAX_ESBUILD_OUTPUT_BYTES,
                )
                .await?
            }
            EsbuildOutcome::ToolFailed { .. } => Vec::new(),
        };
        remote.close().await;
        Ok(RemoteAttempt::Done {
            outcome,
            stderr,
            output,
            worker_blake3,
        })
    }
}
