//! Worker-side execution and shared chunked transfer for pinned esbuild tasks (protocol 20).

use crate::cas::{self, Assembler, AssemblyBudget};
use crate::link::Link;
use crate::node::{Node, lock};
use crate::proto::{
    BlobHash, EsbuildOutcome, EsbuildTaskSpec, EsbuildToolId, JobActivity, JobDestination, JobId,
    JobState, JsLoader, JsTarget, MAX_ESBUILD_OUTPUT_BYTES, MAX_ESBUILD_SOURCE_BYTES,
    MAX_ESBUILD_STDERR_BYTES, MAX_ESBUILD_TIMEOUT_SECS, MAX_ESBUILD_TOOLS, Message, NodeId,
};
use anyhow::{Context, bail, ensure};
use crabfarm_compiler::esbuild::{
    self, BytesOutcome, BytesTransform, Limits, Loader, Target, TrustedTool, parse_blake3_hex,
    validate_sourcefile,
};
use crabfarm_platform::config::EsbuildToolConfig;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Silence allowed while receiving streamed esbuild source or output chunks.
pub(crate) const BLOB_IDLE: Duration = Duration::from_secs(60);
/// Hard cap on transferring one esbuild source or output payload.
pub(crate) const BLOB_TOTAL: Duration = Duration::from_secs(120);
/// Bounded memory budget for in-flight esbuild source/output reassembly.
pub(crate) static ESBUILD_BUDGET: AssemblyBudget = AssemblyBudget::new(16, 256 * 1024 * 1024);

/// A validated local esbuild binary configured on this worker node.
#[derive(Clone, Debug)]
pub(crate) struct VerifiedEsbuildTool {
    pub id: EsbuildToolId,
    pub tool: TrustedTool,
}

/// Validate configured worker esbuild binaries. Invalid or missing entries are
/// logged and excluded instead of preventing the node from starting.
pub(crate) fn load_verified_esbuild_tools(
    configs: &[EsbuildToolConfig],
) -> Vec<VerifiedEsbuildTool> {
    let mut verified = Vec::new();
    let mut seen_versions = HashSet::new();
    for entry in configs.iter().take(MAX_ESBUILD_TOOLS) {
        if !seen_versions.insert(entry.version.clone()) {
            tracing::warn!(
                version = %entry.version,
                "duplicate esbuild_tools version ignored"
            );
            continue;
        }
        let blake3 = match parse_blake3_hex(&entry.blake3) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(version = %entry.version, "invalid esbuild_tools hash: {error:#}");
                continue;
            }
        };
        let tool = match TrustedTool::new(&entry.path, &entry.version, &entry.blake3) {
            Ok(tool) => tool,
            Err(error) => {
                tracing::warn!(version = %entry.version, "invalid esbuild_tools entry: {error:#}");
                continue;
            }
        };
        if let Err(error) = tool.verify() {
            tracing::warn!(version = %entry.version, "esbuild_tools verification failed: {error:#}");
            continue;
        }
        verified.push(VerifiedEsbuildTool {
            id: EsbuildToolId {
                version: entry.version.clone(),
                blake3,
            },
            tool,
        });
    }
    if configs.len() > MAX_ESBUILD_TOOLS {
        tracing::warn!(
            limit = MAX_ESBUILD_TOOLS,
            configured = configs.len(),
            "esbuild_tools truncated to protocol limit"
        );
    }
    verified
}

pub(crate) fn to_compiler_loader(loader: JsLoader) -> Loader {
    match loader {
        JsLoader::Js => Loader::Js,
        JsLoader::Jsx => Loader::Jsx,
        JsLoader::Ts => Loader::Ts,
        JsLoader::Tsx => Loader::Tsx,
    }
}

pub(crate) fn to_compiler_target(target: JsTarget) -> anyhow::Result<Target> {
    match target {
        JsTarget::Esnext => Ok(Target::Esnext),
        JsTarget::Es(year) => Target::es(year),
    }
}

/// Validate wire bounds and path hygiene before receiving any streamed bytes.
pub(crate) fn validate_esbuild_spec(spec: &EsbuildTaskSpec) -> anyhow::Result<()> {
    ensure!(
        !spec.version.is_empty()
            && spec.version.len() <= 64
            && spec
                .version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'),
        "invalid esbuild version string"
    );
    let _ = to_compiler_target(spec.target)?;
    validate_sourcefile(&spec.sourcefile)?;
    ensure!(
        spec.source_size <= MAX_ESBUILD_SOURCE_BYTES as u64,
        "esbuild source exceeds {MAX_ESBUILD_SOURCE_BYTES} bytes"
    );
    ensure!(
        (1..=MAX_ESBUILD_TIMEOUT_SECS).contains(&spec.timeout_secs),
        "esbuild timeout must be between 1 and {MAX_ESBUILD_TIMEOUT_SECS} seconds"
    );
    Ok(())
}

/// Stream plaintext bytes as zstd-compressed `BlobChunk` frames.
/// For 0-byte payloads, sends no frames.
pub(crate) async fn send_blob_chunks(
    link: &Link,
    hash: BlobHash,
    bytes: &[u8],
) -> anyhow::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    for (offset, last, data) in cas::chunks(bytes) {
        link.send(Message::BlobChunk {
            hash,
            offset,
            last,
            data,
        })
        .await?;
    }
    Ok(())
}

/// Receive and verify an exact-size plaintext blob over `BlobChunk` frames.
pub(crate) async fn recv_blob_chunks(
    link: &mut Link,
    expected_hash: BlobHash,
    expected_size: u64,
    max_size: usize,
) -> anyhow::Result<Vec<u8>> {
    ensure!(
        expected_size <= max_size as u64,
        "streamed blob exceeds {max_size} bytes"
    );
    if expected_size == 0 {
        ensure!(
            expected_hash == BlobHash::of(&[]),
            "empty blob hash mismatch"
        );
        return Ok(Vec::new());
    }
    let deadline = tokio::time::Instant::now() + BLOB_TOTAL;
    let mut assembler = Assembler::with_budget(&ESBUILD_BUDGET).with_limit(expected_size);
    loop {
        let wait = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(BLOB_IDLE);
        let msg = tokio::time::timeout(wait, link.recv())
            .await
            .context("timed out waiting for blob chunk")?;
        match msg {
            Some(Message::BlobChunk {
                hash,
                offset,
                last,
                data,
            }) => {
                if let Some(plain) = assembler.push(&hash, offset, last, &data)? {
                    ensure!(
                        hash == expected_hash && plain.len() as u64 == expected_size,
                        "streamed blob does not match declared hash or size"
                    );
                    return Ok(plain);
                }
            }
            Some(Message::Keepalive) => continue,
            Some(Message::Cancel) => bail!("transfer cancelled"),
            Some(_) => bail!("unexpected frame while receiving blob chunks"),
            None => bail!("connection closed before blob transfer completed"),
        }
    }
}

/// Split diagnostics into lines while enforcing the byte limit.
pub(crate) fn stderr_lines(diagnostics: &str) -> Vec<String> {
    let mut used = 0usize;
    let mut lines = Vec::new();
    for line in diagnostics.lines() {
        let bytes = line.len().saturating_add(1);
        if used.saturating_add(bytes) > MAX_ESBUILD_STDERR_BYTES {
            lines.push("[diagnostics truncated]".to_string());
            break;
        }
        used += bytes;
        lines.push(line.to_string());
    }
    lines
}

struct EsbuildServingActivity {
    node: Arc<Node>,
    id: JobId,
    started: Instant,
    state: JobState,
}

impl EsbuildServingActivity {
    fn new(
        node: &Arc<Node>,
        submitter: NodeId,
        sourcefile: &str,
        repo_name: Option<String>,
    ) -> Self {
        let id = JobId(rand::random());
        lock(&node.activity).push(JobActivity {
            job_id: id,
            crate_name: crate::proto::log_safe(&format!("esbuild:{sourcefile}")),
            repo_name: crate::proto::sanitize_repo_name(repo_name),
            started_unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            elapsed_ms: 0,
            destination: Some(JobDestination::Serving(submitter)),
            state: JobState::Queued,
            local_reason: None,
        });
        Self {
            node: node.clone(),
            id,
            started: Instant::now(),
            state: JobState::Disconnected,
        }
    }

    fn running(&self) {
        lock(&self.node.activity).update(self.id, |job| job.state = JobState::Running);
    }
}

impl Drop for EsbuildServingActivity {
    fn drop(&mut self) {
        lock(&self.node.activity).update(self.id, |job| {
            job.elapsed_ms = self.started.elapsed().as_millis() as u64;
            job.state = self.state;
        });
    }
}

impl Node {
    pub(crate) fn advertised_esbuild_tools(&self) -> Vec<EsbuildToolId> {
        self.esbuild_tools
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|entry| entry.id.clone())
            .collect()
    }

    fn find_esbuild_tool(&self, version: &str) -> Option<VerifiedEsbuildTool> {
        self.esbuild_tools
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|entry| entry.id.version == version)
            .cloned()
    }

    /// Execute one validated remote pinned esbuild request on an already-reserved slot.
    pub(super) async fn serve_esbuild(
        self: &Arc<Self>,
        submitter: NodeId,
        link: &mut Link,
        job_id: JobId,
        spec: EsbuildTaskSpec,
        repo_name: Option<String>,
    ) -> anyhow::Result<()> {
        ensure!(spec.job_id == job_id, "EsbuildRequest for a different job");
        validate_esbuild_spec(&spec)?;
        let Some(entry) = self.find_esbuild_tool(&spec.version) else {
            bail!(
                "requested esbuild version {} is not configured on this worker",
                spec.version
            );
        };
        let loader = to_compiler_loader(spec.loader);
        let target = to_compiler_target(spec.target)?;
        let _heartbeat = link.keepalive_ticker(super::HEARTBEAT, || true);
        let source = recv_blob_chunks(
            link,
            spec.source_hash,
            spec.source_size,
            MAX_ESBUILD_SOURCE_BYTES,
        )
        .await?;
        let mut activity =
            EsbuildServingActivity::new(self, submitter, &spec.sourcefile, repo_name);
        link.send(Message::Started).await?;
        activity.running();

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_flag = cancel.clone();
        let tool = entry.tool.clone();
        let sourcefile = spec.sourcefile.clone();
        let inline_sourcemap = spec.inline_sourcemap;
        let timeout = Duration::from_secs(spec.timeout_secs);
        let mut task = tokio::task::spawn_blocking(move || {
            let limits = Limits {
                timeout,
                max_source_bytes: MAX_ESBUILD_SOURCE_BYTES,
                max_output_bytes: MAX_ESBUILD_OUTPUT_BYTES,
            };
            esbuild::transform_bytes(
                &tool,
                BytesTransform {
                    source,
                    sourcefile: &sourcefile,
                    loader,
                    target,
                    inline_sourcemap,
                },
                &limits,
                Some(&cancel_flag),
            )
        });

        let result = tokio::select! {
            joined = &mut task => joined.context("esbuild worker task panicked")?,
            msg = link.recv() => {
                cancel.store(true, Ordering::Relaxed);
                let _ = task.await;
                activity.state = JobState::Disconnected;
                if matches!(msg, Some(Message::Cancel)) {
                    bail!("esbuild task cancelled by submitter");
                }
                bail!("submitter disconnected during esbuild task");
            }
            _ = self.shutdown.cancelled() => {
                cancel.store(true, Ordering::Relaxed);
                let _ = task.await;
                activity.state = JobState::Disconnected;
                bail!("worker shutting down");
            }
        };

        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                activity.state = JobState::Failed;
                return Err(error);
            }
        };

        match outcome {
            BytesOutcome::Published {
                output,
                diagnostics,
            } => {
                let output_hash = BlobHash::of(&output);
                let output_size = output.len() as u64;
                for line in stderr_lines(&diagnostics) {
                    link.send(Message::Stderr { line }).await?;
                }
                link.send(Message::EsbuildResult {
                    outcome: EsbuildOutcome::Ok {
                        output_hash,
                        output_size,
                    },
                    worker_blake3: entry.id.blake3,
                })
                .await?;
                send_blob_chunks(link, output_hash, &output).await?;
                link.send(Message::Exit { code: 0 }).await?;
                self.count("esbuild_served", 1);
                activity.state = JobState::Succeeded;
            }
            BytesOutcome::ToolFailed { code, diagnostics } => {
                for line in stderr_lines(&diagnostics) {
                    link.send(Message::Stderr { line }).await?;
                }
                link.send(Message::EsbuildResult {
                    outcome: EsbuildOutcome::ToolFailed { code },
                    worker_blake3: entry.id.blake3,
                })
                .await?;
                link.send(Message::Exit {
                    code: code.unwrap_or(1),
                })
                .await?;
                self.count("esbuild_served", 1);
                activity.state = JobState::Failed;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
