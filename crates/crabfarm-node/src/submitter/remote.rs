//! Remote job protocol, bounded transfers and result application.

use super::cache::Origin;
use super::compile_timing::{CompileDestination, accumulate};
use super::connection::OPEN_DEADLINE;
use super::outputs::{OutputBudget, Relay, output_allowed, write_temp};
use super::planning::Plan;
use super::{Liveness, RemoteScope, RunningGuard, SubmitInfo};
use crate::cas::{self, Assembler};
use crate::ccache::{self, Captured, EntryOutput};
use crate::link::Link;
use crate::node::{Node, lock};
use crate::proto::{BlobHash, ClientPath, JobSpec, Message, NodeId};
use anyhow::bail;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

mod input_reuse;

/// Uploads smaller than this say nothing about the link speed.
pub(super) const MIN_MEASURED_UPLOAD: u64 = 2 * 1024 * 1024;
/// The whole blob upload of one job (CF-19). The per-frame waits inside it only
/// notice a peer that stops, not one that takes the slot for hours.
pub const UPLOAD_DEADLINE: Duration = Duration::from_secs(600);

/// How long a job link may stay without a frame from the peer, outside blob
/// transfers (CF-25). The executor sends a keepalive every 5 s, so this is six
/// missed beats.
pub const PEER_FRAME_IDLE: Duration = Duration::from_secs(30);
/// Time beyond `job_timeout_min` the whole remote attempt may take: upload,
/// output transfer and the executor's own timeout handling.
pub(super) const JOB_SLACK: Duration = Duration::from_secs(120);

/// How long the node listens for the wrapper's end-of-file before it commits
/// anything to the client's directories (CF-25).
pub(super) const WRAPPER_CHECK: Duration = Duration::from_millis(10);

/// What a finished remote job or cache replay hands back (DESIGN section 16).
#[derive(Default)]
pub(super) struct DoneInfo {
    pub(super) success: bool,
    /// The result, ready to become a cache entry once the wrapper has accepted it.
    pub(super) capture: Option<Captured>,
    /// Output bytes that were applied.
    pub(super) bytes: u64,
}

/// Where the frames of a run come from.
pub(super) enum Source<'a> {
    /// A job on a peer.
    Job { plan: &'a Plan, target: NodeId },
    /// A cache entry, replayed as if a peer had run the job.
    Cache(Origin),
}

pub(super) enum RemoteEnd {
    /// The wrapper closed its connection (it fell back to a local rustc after
    /// the node looked silent) or the node is stopping: no output of this job
    /// is written, the peer was told to stop.
    WrapperGone,
    /// The final `Exit` was relayed to the wrapper.
    Done(DoneInfo),
    /// Nothing usable came back; run locally. The text is for debug logs.
    Fallback(String),
    /// An output embeds the peer's sandbox path (CF-10): nothing was written;
    /// run locally and count it as `SandboxPathInOutput`.
    Tainted,
}

/// The `message` of a rustc JSON diagnostic whose level is `error`, or the text
/// of a plain `error...` line; `None` for everything else.
pub(super) fn first_error_message(line: &str) -> Option<String> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
        return (v.get("level")?.as_str()? == "error")
            .then(|| v.get("message")?.as_str().map(str::to_string))
            .flatten();
    }
    line.starts_with("error").then(|| line.to_string())
}

/// `link.send`, but giving up at `deadline`: a frame waits for room in the
/// queue while the peer does not read, and that must not last for ever.
pub(super) async fn send_by(link: &Link, m: Message, deadline: Instant) -> anyhow::Result<()> {
    match tokio::time::timeout_at(deadline.into(), link.send(m)).await {
        Ok(r) => r,
        Err(_) => bail!("blob upload exceeded its overall deadline"),
    }
}

/// The next frame of a job link. Fails when the peer sent nothing for
/// [`PEER_FRAME_IDLE`] (its executor beats every 5 s, so that peer is gone), when
/// the link closed, or when `deadline` (the whole job) has passed.
pub(super) async fn next_frame(link: &mut Link, deadline: Instant) -> anyhow::Result<Message> {
    next_frame_within(link, deadline, PEER_FRAME_IDLE).await
}

pub(super) async fn next_frame_within(
    link: &mut Link,
    deadline: Instant,
    idle: Duration,
) -> anyhow::Result<Message> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        bail!("remote job exceeded its overall deadline");
    }
    match tokio::time::timeout(idle.min(left), link.recv()).await {
        Ok(Some(m)) => Ok(m),
        Ok(None) => bail!("connection to the peer lost"),
        Err(_) if Instant::now() >= deadline => bail!("remote job exceeded its overall deadline"),
        Err(_) => bail!("peer silent"),
    }
}

impl Node {
    pub(super) async fn run_remote(
        self: &Arc<Self>,
        wrapper: &mut Link,
        plan: &Plan,
        info: &SubmitInfo,
        record: bool,
        live: &Liveness,
    ) -> RemoteEnd {
        let _running = RunningGuard::new(self, true);
        let _remote = RemoteScope::new(live);
        // One deadline for the whole open phase, however many targets and
        // addresses: cargo waits for this, so it must be short.
        let deadline = tokio::time::Instant::now() + OPEN_DEADLINE;
        for target in plan.targets.iter().take(2) {
            let started = Instant::now();
            let was_reserved = lock(&live.remote_timing).reserve.unwrap_or_default();
            let link = self
                .open_job_link(*target, plan.spec.job_id, live, deadline)
                .await;
            {
                let mut timing = lock(&live.remote_timing);
                let reserved = timing
                    .reserve
                    .unwrap_or_default()
                    .saturating_sub(was_reserved);
                accumulate(
                    &mut timing.connect,
                    started.elapsed().saturating_sub(reserved),
                );
            }
            let Some(link) = link else { continue };

            lock(&plan.pending).take();
            self.note_activity(live, |job| {
                job.destination = Some(crate::proto::JobDestination::Remote(*target));
                job.state = crate::proto::JobState::Running;
            });
            let started = Instant::now();
            let end = self
                .drive_remote(
                    wrapper,
                    link,
                    &plan.spec,
                    info,
                    Source::Job {
                        plan,
                        target: *target,
                    },
                    // Only a job the cache may hold (`ctx` exists): a
                    // sensitive or local-only job leaves nothing in the store.
                    record,
                    live,
                )
                .await;
            if matches!(end, RemoteEnd::Done(_)) {
                tracing::debug!(
                    crate_name = plan.spec.crate_name.as_str(),
                    ms = started.elapsed().as_millis() as u64,
                    "remote job done"
                );
            }
            return end;
        }
        RemoteEnd::Fallback("no peer accepted the job".into())
    }

    /// Run the job on one open job connection (or replay a cache entry from
    /// one) and apply what comes back. `record`: keep the result for the
    /// compile cache.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn drive_remote(
        self: &Arc<Self>,
        wrapper: &mut Link,
        mut link: Link,
        spec: &JobSpec,
        info: &SubmitInfo,
        source: Source<'_>,
        record: bool,
        live: &Liveness,
    ) -> RemoteEnd {
        match self
            .drive_remote_inner(wrapper, &mut link, spec, info, source, record, live)
            .await
        {
            Ok(end) => {
                link.close().await;
                end
            }
            Err(e) => {
                let _ = link.send(Message::Cancel).await;
                link.close().await;
                RemoteEnd::Fallback(format!("{e:#}"))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn drive_remote_inner(
        self: &Arc<Self>,
        wrapper: &mut Link,
        link: &mut Link,
        spec: &JobSpec,
        info: &SubmitInfo,
        source: Source<'_>,
        record: bool,
        live: &Liveness,
    ) -> anyhow::Result<RemoteEnd> {
        match &source {
            Source::Job { .. } => {
                link.send(Message::JobRequest {
                    spec: spec.clone(),
                    blob_key: self.id.blob_key,
                })
                .await?
            }
            Source::Cache(Origin::Farm) => {
                let key = ccache::cache_key(spec);
                link.send(Message::CacheFetch {
                    key: key.0,
                    cache_paths: spec.cache_paths.clone(),
                })
                .await?;
            }
            Source::Cache(Origin::Local) => {}
        }
        let mut inputs = matches!(source, Source::Job { .. })
            .then(|| input_reuse::InputReuse::new(&spec.inputs))
            .transpose()?;
        let mut capture = Captured {
            outputs: Vec::new(),
            lines: Vec::new(),
            dep_info: None,
        };
        // A result that cannot be recorded in full is not recorded at all.
        let mut record = record;
        let mut line_bytes = 0usize;
        let mut applied = 0u64;
        // One deadline for the whole attempt: a peer that trickles stderr lines
        // is "alive" to the idle limit but cannot keep the job past this.
        let job_deadline =
            Instant::now() + Duration::from_secs(self.cfg.job_timeout_min.max(1) * 60) + JOB_SLACK;
        let mut pending: Option<(Assembler, ClientPath, BlobHash, u64, Instant)> = None;
        // Outputs are applied at `Exit`, except clean metadata and dep-info
        // files, which are applied at their notification line so cargo can
        // pipeline (CF-16). A tainted job leaves no other file behind.
        let mut relay = Relay::default();
        let mut budget = OutputBudget::default();
        // Started with the job: all `NeedBlobs` rounds share it.
        let upload_deadline = Instant::now() + UPLOAD_DEADLINE;
        let style = spec.out_dir.style;
        // The first `error` diagnostic of the job, for the log when it exits
        // nonzero: a remote failure that a local run then cures needs a cause.
        let mut first_error: Option<String> = None;
        let mut compile_started = None;
        loop {
            let m = next_frame(link, job_deadline).await?;
            live.touch();
            match m {
                Message::NeedBlobs { hashes } => {
                    let Source::Job { plan, target } = &source else {
                        bail!("a cache entry asked for blobs");
                    };
                    inputs
                        .as_mut()
                        .ok_or_else(|| anyhow::anyhow!("input request after compiler start"))?
                        .requested(&hashes)?;
                    // The upload has its own deadline; its chunks count as progress.
                    let began = Instant::now();
                    let sent = self
                        .upload_blobs(link, plan, *target, &hashes, upload_deadline, live)
                        .await;
                    accumulate(&mut lock(&live.remote_timing).upload, began.elapsed());
                    sent?;
                }
                // The executor's heartbeat: the job is alive, nothing to apply.
                Message::Started => {
                    if let Some(inputs) = inputs.take() {
                        compile_started = Some(Instant::now());
                        self.count_many(&inputs.counters());
                    }
                }
                Message::Timing { stage, elapsed_ms } => {
                    // Timing is informational. Ignore duplicates, cache frames
                    // and implausible durations; never affect job acceptance.
                    if compile_started.is_some()
                        && Duration::from_millis(elapsed_ms) <= live.base.elapsed()
                    {
                        let mut timing = lock(&live.remote_timing);
                        let slot = match stage {
                            crate::proto::TimingStage::SandboxPreparation => &mut timing.sandbox,
                            crate::proto::TimingStage::Compiler => &mut timing.compiler,
                        };
                        slot.get_or_insert(Duration::from_millis(elapsed_ms));
                    }
                }

                Message::Keepalive => {}
                Message::Stderr { line } => {
                    if pending.is_some() {
                        bail!("stderr inside an output transfer");
                    }
                    // An early notice moves a staged file into the client's
                    // directory: only for a wrapper that is still waiting.
                    if crate::rewrite::artifact(&line).is_some() && self.wrapper_gone(wrapper).await
                    {
                        let _ = link.send(Message::Cancel).await;
                        return Ok(RemoteEnd::WrapperGone);
                    }
                    if first_error.is_none() {
                        first_error = first_error_message(&line);
                    }
                    if record {
                        line_bytes += line.len() + 1;
                        if line_bytes > ccache::MAX_LINES_BYTES {
                            record = false;
                        } else {
                            capture.lines.push((false, line.clone()));
                        }
                    }
                    if let Some((m, early)) = relay.offer(Message::Stderr { line }, style)? {
                        if early {
                            self.count("early_notices", 1);
                        }
                        if wrapper.send(m).await.is_err() {
                            let _ = link.send(Message::Cancel).await;
                            return Ok(RemoteEnd::Done(DoneInfo::default()));
                        }
                    }
                }
                Message::Stdout { line } => {
                    if pending.is_some() {
                        bail!("stdout inside an output transfer");
                    }
                    if record {
                        line_bytes += line.len() + 1;
                        if line_bytes > ccache::MAX_LINES_BYTES {
                            record = false;
                        } else {
                            capture.lines.push((true, line.clone()));
                        }
                    }
                    if let Some((m, _)) = relay.offer(Message::Stdout { line }, style)?
                        && wrapper.send(m).await.is_err()
                    {
                        let _ = link.send(Message::Cancel).await;
                        return Ok(RemoteEnd::Done(DoneInfo::default()));
                    }
                }
                Message::Output { path, hash, size } => {
                    if pending.is_some() {
                        bail!("output started inside an output transfer");
                    }
                    if !output_allowed(&spec.out_dir, &info.produces, &path) {
                        bail!("peer sent an output outside the job's out-dir");
                    }
                    if size > cas::MAX_BLOB_BYTES {
                        bail!("output too large");
                    }
                    budget.admit(size)?;
                    pending = Some((Assembler::default(), path, hash, size, Instant::now()));
                }
                Message::BlobChunk {
                    hash,
                    offset,
                    last,
                    data,
                } => {
                    let Some((asm, path, want, size, _)) = pending.as_mut() else {
                        bail!("blob chunk without an output")
                    };
                    if hash != *want || offset > *size {
                        bail!("unexpected blob chunk");
                    }
                    if let Some(plain) = asm.push(&hash, offset, last, &data)? {
                        if plain.len() as u64 != *size {
                            bail!("output size differs from its announcement");
                        }
                        let dest = path.to_local();
                        let n = plain.len() as u64;
                        let to = dest.clone();
                        let node = self.clone();
                        let hash = *want;
                        let keep = record;
                        let (tmp, kept, dep) = self
                            .tasks
                            .blocking(move || {
                                let tmp = write_temp(&to, &plain)?;
                                // The compile cache keeps what it can verify later.
                                let kept = keep
                                    && node
                                        .active_cache()
                                        .is_some_and(|c| c.put_blob(&hash, &plain).is_ok());
                                let dep = (keep && to.extension().is_some_and(|e| e == "d"))
                                    .then(|| String::from_utf8(plain).ok())
                                    .flatten();
                                anyhow::Ok((tmp, kept, dep))
                            })
                            .await??;
                        relay.staged.add(path.clone(), tmp, dest);
                        if !matches!(source, Source::Cache(Origin::Local)) {
                            self.count("bytes_down", n);
                        }
                        applied += n;
                        if record {
                            if kept {
                                capture.outputs.push(EntryOutput {
                                    path: path.clone(),
                                    hash,
                                    size: n,
                                });
                                if dep.is_some() {
                                    capture.dep_info = dep;
                                }
                            } else {
                                record = false;
                            }
                        }
                        if let Some((_, _, _, _, started)) = pending.take()
                            && matches!(source, Source::Job { .. })
                        {
                            accumulate(&mut lock(&live.remote_timing).output, started.elapsed());
                        }
                    }
                }
                Message::Tainted { .. } => {
                    // The peer's sandbox path is inside an output: use none of them.
                    relay.taint();
                    let _ = link.send(Message::Cancel).await;
                    return Ok(RemoteEnd::Tainted);
                }
                Message::Exit { code } => {
                    if pending.is_some() {
                        bail!("exit inside an output transfer");
                    }
                    // Measure through returned outputs, excluding preparation and input upload.
                    let compile_elapsed = compile_started.map(|started| started.elapsed());
                    // Files first, then the lines that announce them, then `Exit`.
                    if self.wrapper_gone(wrapper).await {
                        let _ = link.send(Message::Cancel).await;
                        return Ok(RemoteEnd::WrapperGone);
                    }
                    let ok = code == 0;
                    self.note_activity(live, |job| {
                        if matches!(source, Source::Cache(_)) {
                            job.destination = Some(crate::proto::JobDestination::Cache);
                        }
                        job.state = if ok {
                            crate::proto::JobState::Succeeded
                        } else {
                            crate::proto::JobState::Failed
                        };
                    });
                    if !ok {
                        // Info: only the crate name and the first error message
                        // (peer text, escaped and cut), never more of the output.
                        tracing::info!(
                            crate_name = spec.crate_name.as_str(),
                            code,
                            "remote compile failed: {}",
                            crate::proto::log_safe(
                                first_error.as_deref().unwrap_or("no error line")
                            )
                        );
                    }
                    let held = {
                        let mut r = std::mem::take(&mut relay);
                        self.tasks.blocking(move || r.finish(ok)).await??
                    };
                    lock(&self.depgraph).finish(&info.produces, code == 0);
                    if let Source::Job { .. } = &source {
                        self.count(
                            if code == 0 {
                                "remote_ok"
                            } else {
                                "remote_exit_nonzero"
                            },
                            1,
                        );
                    }
                    for m in held {
                        if wrapper.send(m).await.is_err() {
                            let _ = link.send(Message::Cancel).await;
                            return Ok(RemoteEnd::Done(DoneInfo::default()));
                        }
                    }
                    if let Source::Job { target, .. } = &source
                        && !spec.no_retain
                    {
                        let mut peers = lock(&self.peers);
                        if let Some(p) = peers.get_mut(target) {
                            if p.sent.len() > crate::node::MAX_SENT_HASHES {
                                p.sent.clear();
                            }
                            p.sent.extend(spec.inputs.iter().map(|i| i.hash));
                        }
                    }
                    let delivered = wrapper.send(Message::Exit { code }).await.is_ok();
                    // The wrapper has its answer; it speaks again only to ask
                    // for a local retry, and `handle_submit` resumes the
                    // keepalives then.
                    live.stopped.store(true, Ordering::Release);
                    if delivered
                        && ok
                        && let Some(elapsed) = compile_elapsed
                    {
                        self.record_compile_timing(CompileDestination::Remote, live, elapsed)
                            .await;
                    }
                    return Ok(RemoteEnd::Done(DoneInfo {
                        success: delivered && ok,
                        capture: (record && code == 0).then_some(capture),
                        bytes: applied,
                    }));
                }
                Message::Error { message } => {
                    bail!("peer reported: {}", crate::proto::log_safe(&message))
                }
                _ => bail!("unexpected message from the peer"),
            }
        }
    }

    /// The wrapper that submitted this job went away (it ran rustc itself after
    /// a silence, or died), or the node is shutting down. Checked immediately
    /// before anything is written to the client's directories: a node that was
    /// only stalled and resumes must not rename remote outputs onto files the
    /// wrapper's local rustc is writing (CF-25).
    pub(super) async fn wrapper_gone(&self, wrapper: &mut Link) -> bool {
        self.shutdown.is_cancelled() || wrapper.peer_gone(WRAPPER_CHECK).await
    }

    pub(super) async fn upload_blobs(
        self: &Arc<Self>,
        link: &Link,
        plan: &Plan,
        target: NodeId,
        hashes: &[BlobHash],
        deadline: Instant,
        live: &Liveness,
    ) -> anyhow::Result<()> {
        let started = Instant::now();
        let mut wire = 0u64;
        for h in hashes {
            let path = plan
                .files
                .get(h)
                .ok_or_else(|| anyhow::anyhow!("peer asked for a blob this job does not have"))?
                .clone();
            let data = self
                .tasks
                .blocking(move || crabfarm_compiler::artifacts::read_output(&path))
                .await??;
            // The file may have changed since it was hashed; the build is then
            // not what cargo asked for, so do not ship it.
            if BlobHash::of(&data) != *h {
                bail!("an input file changed while the job was prepared");
            }
            for (offset, last, chunk) in cas::chunks(&data) {
                wire += chunk.len() as u64;
                send_by(
                    link,
                    Message::BlobChunk {
                        hash: *h,
                        offset,
                        last,
                        data: chunk,
                    },
                    deadline,
                )
                .await?;
                live.touch();
            }
        }
        self.count("bytes_up", wire);
        if wire >= MIN_MEASURED_UPLOAD {
            let secs = started.elapsed().as_secs_f64().max(0.001);
            let bps = ((wire as f64 * 8.0) / secs) as u64;
            if let Some(p) = lock(&self.peers).get_mut(&target) {
                let blended = (p.bandwidth_bps as f64 * 0.7 + bps as f64 * 0.3) as u64;
                p.bandwidth_bps = blended.clamp(1_000_000, 100_000_000_000);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
