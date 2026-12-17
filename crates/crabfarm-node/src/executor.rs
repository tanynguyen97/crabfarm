//! Executing side of a job connection (DESIGN section 9): `Reserve` ->
//! `JobRequest` -> blobs -> rustc -> frames back to the submitter.

use crate::cas::{self, Assembler};
use crate::ccache::{self, CacheKey, Captured, Entry, EntryOutput};
use crate::exec::{self, ExecAborted, ExecContext, ExecEvent};
use crate::link::Link;
use crate::node::{Node, lock};
use crate::proto::{
    BlobHash, JobActivity, JobDestination, JobId, JobSpec, JobState, Message, NodeId,
};
use anyhow::{Context, bail};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// The executor sends `Message::Keepalive` this often while a job is on its
/// slot; the submitter gives up on 30 s without any frame (CF-25).
pub const HEARTBEAT: Duration = Duration::from_secs(5);
/// How long a reserved slot waits for the `JobRequest`.
const REQUEST_WAIT: Duration = Duration::from_secs(30);
/// Silence while the submitter uploads blobs.
const BLOB_WAIT: Duration = Duration::from_secs(60);
/// The whole upload of one job (CF-19).
const BLOB_TOTAL: Duration = Duration::from_secs(600);

/// Each accepted serving attempt has a node-local history id: peer-chosen job
/// ids can repeat across requesters and retries. Dropped connection tasks must
/// finish their metadata too, including when shutdown interrupts an upload.
struct ServingActivity {
    node: Arc<Node>,
    id: JobId,
    started: Instant,
    state: JobState,
}

impl ServingActivity {
    fn new(node: &Arc<Node>, submitter: NodeId, spec: &JobSpec, repo_name: Option<String>) -> Self {
        let id = JobId(rand::random());
        lock(&node.activity).push(JobActivity {
            job_id: id,
            crate_name: crate::proto::log_safe(&spec.crate_name),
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

impl Drop for ServingActivity {
    fn drop(&mut self) {
        lock(&self.node.activity).update(self.id, |job| {
            job.elapsed_ms = self.started.elapsed().as_millis() as u64;
            job.state = self.state;
        });
    }
}

impl Node {
    /// Handle one job connection whose first frame was `Reserve`.
    pub async fn serve_job(self: &Arc<Self>, submitter: NodeId, mut link: Link, job_id: JobId) {
        let Some(slot) = self.reserve_slot() else {
            let _ = link.send(Message::Busy { job_id }).await;
            link.close().await;
            return;
        };
        let result = self.serve_reserved(submitter, &mut link, job_id).await;
        if let Err(error) = result {
            let message = error
                .downcast_ref::<exec::CrossStyleRefusal>()
                .map(ToString::to_string)
                .unwrap_or_else(|| "job refused or execution failed".into());
            tracing::debug!(reason = message, "job connection failed");
            let _ = link.send(Message::Error { message }).await;
        }
        drop(slot);
        link.close().await;
    }

    async fn serve_reserved(
        self: &Arc<Self>,
        submitter: NodeId,
        link: &mut Link,
        job_id: JobId,
    ) -> anyhow::Result<()> {
        link.send(Message::Reserved { job_id }).await?;
        let first = tokio::time::timeout(REQUEST_WAIT, link.recv())
            .await
            .context("no JobRequest after Reserve")?;
        let (mut spec, blob_key, install, repo_name) = match first {
            Some(Message::JobRequest {
                spec,
                blob_key,
                repo_name,
            }) => (spec, blob_key, true, repo_name),
            Some(Message::DiagnosticJob { spec, blob_key }) => (spec, blob_key, false, None),
            _ => bail!("expected a job request"),
        };
        if !install {
            spec.no_retain = true;
        }
        if spec.job_id != job_id {
            bail!("JobRequest for a different job");
        }
        // From here to the end of the job the submitter hears from this node
        // every few seconds, whatever rustc does: its per-frame idle limit is
        // how it notices a machine that froze or lost its network (CF-25).
        let _heartbeat = link.keepalive_ticker(HEARTBEAT, || true);
        // Caps, arguments and environment are checked before any blob is
        // received or written (CF-8); a refusal makes the submitter run locally.
        exec::validate_spec(
            &spec,
            &self.cfg.accept_env,
            self.cfg.accept_build_env,
            &self.host_triple,
            &self.data_dir.join("jobs"),
        )?;
        if let Some(expected) = spec.link_profile {
            anyhow::ensure!(self.cfg.remote_linking, "executable linking disabled");
            let installed = self
                .toolchains
                .installed_for(&spec.toolchain, &spec.target)
                .context("link profile requires an installed toolchain")?;
            let profile = self
                .tasks
                .blocking(move || crabfarm_compiler::msvc_linking::discover(&installed.rustc))
                .await??;
            anyhow::ensure!(profile.fingerprint == expected, "link profile mismatch");
        }
        let toolchain = if install {
            None
        } else {
            Some(
                self.toolchains
                    .installed_for(&spec.toolchain, &spec.target)
                    .context("diagnostic requires an installed compiler and target")?,
            )
        };
        let mut activity = ServingActivity::new(self, submitter, &spec, repo_name);
        let result = self
            .serve_validated(submitter, link, spec, blob_key, toolchain, &activity)
            .await;
        activity.state = match &result {
            Ok(state) => *state,
            Err(error)
                if matches!(
                    error.downcast_ref::<ExecAborted>(),
                    Some(ExecAborted::Cancelled)
                ) =>
            {
                JobState::Disconnected
            }
            Err(_) => JobState::Failed,
        };
        result.map(|_| ())
    }

    async fn serve_validated(
        self: &Arc<Self>,
        submitter: NodeId,
        link: &mut Link,
        spec: JobSpec,
        blob_key: [u8; 32],
        installed_only: Option<crate::toolchain::Installed>,
        activity: &ServingActivity,
    ) -> anyhow::Result<JobState> {
        // From here on no other job's cleanup or an eviction may delete a blob
        // this job needs, including the ones still to be uploaded.
        let _pin = self
            .store
            .pin(submitter, spec.inputs.iter().map(|i| i.hash));
        let _retention = InputRetention {
            node: self,
            owner: submitter,
            inputs: &spec.inputs,
            no_retain: spec.no_retain || !self.settings().retain_blobs,
        };

        let timeout = Duration::from_secs(self.cfg.job_timeout_min.max(1) * 60);
        let ctx = ExecContext {
            cleanup: &self.cleanup,
            jobs_dir: self.data_dir.join("jobs"),
            store: &self.store,
            jobserver: &self.jobserver,
            owner: submitter,
            key: blob_key,
            timeout,
            accept_env: &self.cfg.accept_env,
            accept_build_env: self.cfg.accept_build_env,
        };
        let missing = exec::missing_inputs(&ctx, &spec);
        if !missing.is_empty() {
            link.send(Message::NeedBlobs {
                hashes: missing.clone(),
            })
            .await?;
            self.receive_blobs(link, submitter, &blob_key, &spec, &missing)
                .await?;
        }

        let Some(toolchain) =
            installed_only.or_else(|| self.toolchains.resolve(&spec.toolchain, &spec.target))
        else {
            // The submitter falls back; resolve() has started an install if allowed.
            self.status_changed();
            bail!("toolchain or target not available on this node");
        };

        let started = Instant::now();
        let cancel = self.shutdown.child_token();
        let (etx, mut erx) = mpsc::channel::<ExecEvent>(64);
        let node = self.clone();
        let mut spec2 = spec.clone();
        spec2.no_retain |= !self.settings().retain_blobs;
        let cancel2 = cancel.clone();
        let run = self.tasks.cooperative(async move {
            let ctx = ExecContext {
                cleanup: &node.cleanup,
                jobs_dir: node.data_dir.join("jobs"),
                store: &node.store,
                jobserver: &node.jobserver,
                owner: submitter,
                key: blob_key,
                timeout,
                accept_env: &node.cfg.accept_env,
                accept_build_env: node.cfg.accept_build_env,
            };
            exec::run(&ctx, &spec2, &toolchain, etx, cancel2).await
        });

        // rustc may be silent for long; the job timeout bounds this phase.
        link.set_idle(None);
        let mut peer_gone = false;
        let mut receiving = true;
        let mut exit_code: Option<i32> = None;
        let mut compile_started = None;
        let mut compile_elapsed = None;
        // What this job produced, for the farm's compile cache (DESIGN
        // section 16): never for a job the submitter marked `no_retain` and
        // never when this node keeps nothing (`retain_blobs = false`).
        let mut rec = (self.cache_enabled() && !spec.no_retain).then(Recorder::new);
        loop {
            tokio::select! {
                ev = erx.recv() => {
                    let Some(ev) = ev else { break };
                    let sent = match ev {
                        ExecEvent::Started => {
                            compile_started = Some(Instant::now());
                            activity.running();
                            link.send(Message::Started).await
                        },
                        ExecEvent::Timing { stage, elapsed_ms } => {
                            link.send(Message::Timing { stage, elapsed_ms }).await
                        },
                        ExecEvent::Stderr(line) => {
                            if let Some(r) = rec.as_mut() {
                                r.line(false, &line);
                            }
                            link.send(Message::Stderr { line }).await
                        }
                        ExecEvent::Stdout(line) => {
                            if let Some(r) = rec.as_mut() {
                                r.line(true, &line);
                            }
                            link.send(Message::Stdout { line }).await
                        }
                        ExecEvent::Output { path, hash, data } => {
                            let sent = send_output(link, path.clone(), hash, &data).await;
                            if let Some(r) = rec.as_mut() {
                                r.output(self, path, hash, data).await;
                            }
                            sent
                        }
                        ExecEvent::Tainted(path) => link.send(Message::Tainted { path }).await,
                        ExecEvent::Exit(code) => {
                            exit_code = Some(code);
                            let sent = link.send(Message::Exit { code }).await;
                            compile_elapsed = compile_started.map(|start| start.elapsed());
                            sent
                        }
                    };
                    if sent.is_err() {
                        cancel.cancel();
                        peer_gone = true;
                    }
                }
                m = link.recv(), if receiving && !peer_gone => match m {
                    Some(Message::Cancel) | None => {
                        receiving = false;
                        // The submitter normally closes after receiving Exit.
                        // That must not turn a finished compile into a disconnect.
                        if exit_code.is_none() {
                            peer_gone = true;
                            cancel.cancel();
                        }
                    }
                    Some(_) => {}
                },
                _ = self.shutdown.cancelled() => cancel.cancel(),
            }
        }
        let outcome = run
            .await
            .context("job task panicked")?
            .unwrap_or_else(|| Err(anyhow::Error::from(ExecAborted::Cancelled)));
        self.count("served", 1);
        if outcome.is_ok()
            && exit_code == Some(0)
            && !peer_gone
            && let Some(elapsed) = compile_elapsed
        {
            self.record_serving_compile_timing(&spec, elapsed);
        }
        if let Some(r) = rec
            && outcome.is_ok()
            && exit_code == Some(0)
            && !peer_gone
        {
            r.finish(self, &spec).await;
        }
        match outcome {
            Ok(()) => {
                tracing::info!(
                    crate_name = crate::proto::log_safe(&spec.crate_name).as_str(),
                    code = exit_code.unwrap_or(-1),
                    ms = started.elapsed().as_millis() as u64,
                    "served job"
                );
                Ok(if peer_gone {
                    JobState::Disconnected
                } else if exit_code == Some(0) {
                    JobState::Succeeded
                } else {
                    JobState::Failed
                })
            }
            Err(e) => match e.downcast_ref::<ExecAborted>() {
                Some(ExecAborted::Cancelled) => Ok(JobState::Disconnected),
                // The submitter was told (`Tainted`) and reruns the job itself.
                Some(ExecAborted::Tainted) => Ok(JobState::Failed),
                Some(ExecAborted::Timeout) => bail!("job timed out"),
                None => Err(e),
            },
        }
    }

    /// Receive exactly the requested blobs into the store.
    async fn receive_blobs(
        self: &Arc<Self>,
        link: &mut Link,
        owner: NodeId,
        key: &[u8; 32],
        spec: &JobSpec,
        missing: &[BlobHash],
    ) -> anyhow::Result<()> {
        let key = *key;
        receive_blobs_into(link, spec, missing, BLOB_WAIT, BLOB_TOTAL, |hash, plain| {
            let node = self.clone();
            // The receive scope can be cancelled while this write is in flight.
            // Keep its pin (and non-retention cleanup) with the write itself.
            let no_retain = spec.no_retain || !self.settings().retain_blobs;
            let pin_node = node.clone();
            async move {
                node.tasks
                    .blocking(move || {
                        let _pin = pin_node.store.pin(owner, [hash]);
                        let result = pin_node.store.put(owner, &key, &hash, &plain);
                        if no_retain || !pin_node.settings().retain_blobs {
                            let _ = pin_node.store.remove(owner, &hash);
                        }
                        result
                    })
                    .await?
            }
        })
        .await
    }
}

/// Request input removal before the outer pin is released, including failed
/// uploads and jobs that were already running when retention was switched off.
struct InputRetention<'a> {
    node: &'a Node,
    owner: NodeId,
    inputs: &'a [crate::proto::InputFile],
    no_retain: bool,
}

impl Drop for InputRetention<'_> {
    fn drop(&mut self) {
        if self.no_retain || !self.node.settings().retain_blobs {
            for input in self.inputs {
                let _ = self.node.store.remove(self.owner, &input.hash);
            }
        }
    }
}

/// Receive the `missing` blobs of `spec` from `link`, handing each complete one
/// to `put`. Two limits apply (CF-19): no frame may take longer than
/// `frame_wait`, and the whole upload may not take longer than `total_wait`, so
/// a submitter that sends one chunk every few seconds cannot hold a reserved
/// slot for ever.
async fn receive_blobs_into<F: std::future::Future<Output = anyhow::Result<()>>>(
    link: &mut Link,
    spec: &JobSpec,
    missing: &[BlobHash],
    frame_wait: Duration,
    total_wait: Duration,
    mut put: impl FnMut(BlobHash, Vec<u8>) -> F,
) -> anyhow::Result<()> {
    let mut want: HashMap<BlobHash, u64> = HashMap::new();
    for h in missing {
        if let Some(i) = spec.inputs.iter().find(|i| i.hash == *h) {
            want.insert(*h, i.size);
        }
    }
    let mut asm: HashMap<BlobHash, Assembler> = HashMap::new();
    let deadline = Instant::now() + total_wait;
    while !want.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!("blob upload exceeded its overall deadline");
        }
        let m = match tokio::time::timeout(frame_wait.min(left), link.recv()).await {
            Ok(m) => m,
            Err(_) if Instant::now() >= deadline => {
                bail!("blob upload exceeded its overall deadline")
            }
            Err(_) => bail!("blob upload stalled"),
        };
        match m {
            Some(Message::BlobChunk {
                hash,
                offset,
                last,
                data,
            }) => {
                let size = *want
                    .get(&hash)
                    .context("peer sent a blob that was not requested")?;
                if offset > size {
                    bail!("blob chunk beyond the declared size");
                }
                let a = asm.entry(hash).or_default();
                if let Some(plain) = a.push(&hash, offset, last, &data)? {
                    if plain.len() as u64 != size {
                        bail!("blob size differs from the job's declaration");
                    }
                    put(hash, plain).await?;
                    want.remove(&hash);
                    asm.remove(&hash);
                }
            }
            Some(Message::Cancel) | None => return Err(ExecAborted::Cancelled.into()),
            Some(_) => bail!("unexpected message during blob upload"),
        }
    }
    Ok(())
}

/// What a job on this node produced, collected as it is sent, to become a
/// cache entry when the job ends well. Blobs go into the cache store as they
/// arrive, so nothing but their hashes is kept in memory.
struct Recorder {
    capture: Captured,
    line_bytes: usize,
    ok: bool,
}

impl Recorder {
    fn new() -> Recorder {
        Recorder {
            capture: Captured {
                outputs: Vec::new(),
                lines: Vec::new(),
                dep_info: None,
            },
            line_bytes: 0,
            ok: true,
        }
    }

    fn line(&mut self, stdout: bool, line: &str) {
        self.line_bytes += line.len() + 1;
        if self.line_bytes > ccache::MAX_LINES_BYTES {
            self.ok = false;
        } else if self.ok {
            self.capture.lines.push((stdout, line.to_string()));
        }
    }

    async fn output(
        &mut self,
        node: &Arc<Node>,
        path: crate::proto::ClientPath,
        hash: BlobHash,
        data: Vec<u8>,
    ) {
        if !self.ok {
            return;
        }
        let size = data.len() as u64;
        let is_dep = path.path.ends_with(".d");
        let n = node.clone();
        let kept = node
            .tasks
            .blocking(move || {
                let put = n
                    .active_cache()
                    .is_some_and(|c| c.put_blob(&hash, &data).is_ok());
                (put, is_dep.then(|| String::from_utf8(data).ok()).flatten())
            })
            .await;
        match kept {
            Ok((true, dep)) => {
                if dep.is_some() {
                    self.capture.dep_info = dep;
                }
                self.capture.outputs.push(EntryOutput { path, hash, size });
            }
            _ => self.ok = false,
        }
    }

    async fn finish(self, node: &Arc<Node>, spec: &JobSpec) {
        if !self.ok {
            return;
        }
        node.store_result(spec, self.capture).await;
    }
}

/// Serve a peer's `CacheFetch` (the first frame of a connection it opened
/// after a `CacheHave` on the control connection, DESIGN section 16): the
/// entry is replayed like a finished job. At most [`SERVE_CACHE_LIMIT`] are
/// served at once, and none when this node keeps no cache (`cache = false` or
/// `retain_blobs = false`); the answer is then an `Error` and the asker runs
/// the job normally.
pub const SERVE_CACHE_LIMIT: usize = 8;
/// The whole replay of one entry.
const REPLAY_TOTAL: Duration = Duration::from_secs(600);

impl Node {
    pub async fn serve_cache(
        self: &Arc<Self>,
        link: Link,
        key: [u8; 32],
        cache_paths: Vec<(crate::proto::ClientPath, crate::proto::ClientPath)>,
    ) {
        let _permit = self.cache_serve_sem.clone().try_acquire_owned().ok();
        let ck = CacheKey(key);
        let node = self.clone();
        let entry = match (&_permit, self.cache_enabled()) {
            (Some(_), true) => self
                .tasks
                .blocking(move || node.active_cache()?.lookup(&ck))
                .await
                .ok()
                .flatten(),
            _ => None,
        };
        let Some(entry) = entry else {
            let _ = link
                .send(Message::Error {
                    message: "no such cache entry".into(),
                })
                .await;
            link.close().await;
            return;
        };
        let node = self.clone();
        let e2 = entry.clone();
        let loaded = self
            .tasks
            .blocking(move || {
                let cc = node.active_cache()?;
                match cc.load(&e2) {
                    Ok(f) => Some(f),
                    Err(err) => {
                        // Tampered or half-evicted: the entry goes, the asker runs normally.
                        tracing::info!("cache entry unusable: {err:#}");
                        cc.forget(&ck, &e2);
                        None
                    }
                }
            })
            .await
            .ok()
            .flatten();
        let Some(files) = loaded else {
            let _ = link
                .send(Message::Error {
                    message: "cache entry unusable".into(),
                })
                .await;
            link.close().await;
            return;
        };
        let relocated = relocate_entry(entry, files, &cache_paths);
        let Ok((entry, files)) = relocated else {
            let _ = link
                .send(Message::Error {
                    message: "cache path bindings refused".into(),
                })
                .await;
            link.close().await;
            return;
        };
        let sent = tokio::time::timeout(REPLAY_TOTAL, replay_entry(&link, &entry, &files)).await;
        if matches!(sent, Ok(Ok(()))) {
            self.count("cache_served", 1);
        }
        link.close().await;
    }
}

/// Authenticate/load before relocating text. Binary artifacts are never edited.
pub(crate) fn relocate_entry(
    mut entry: Entry,
    mut files: Vec<Vec<u8>>,
    roots: &[(crate::proto::ClientPath, crate::proto::ClientPath)],
) -> anyhow::Result<(Entry, Vec<Vec<u8>>)> {
    anyhow::ensure!(
        roots.len() <= 32 && entry.cache_paths.len() <= 32,
        "too many path bindings"
    );
    for (physical, logical) in roots.iter().chain(&entry.cache_paths) {
        anyhow::ensure!(
            crate::proto::ClientPath::parse(physical.style, &physical.path).as_ref()
                == Some(physical)
                && crate::proto::ClientPath::parse(logical.style, &logical.path).as_ref()
                    == Some(logical),
            "invalid path binding"
        );
    }
    let rewrite = crabfarm_compiler::cache_paths::relocation(&entry.cache_paths, roots)
        .context("incompatible cache path roles")?;
    anyhow::ensure!(
        entry.outputs.len() == files.len(),
        "incomplete cache replay"
    );
    let mut total = 0u64;
    for (output, data) in entry.outputs.iter_mut().zip(&mut files) {
        output.path =
            crabfarm_compiler::cache_paths::relocate_path(&output.path, &entry.cache_paths, roots);
        if output.path.path.ends_with(".d") {
            *data = rewrite.dep_info(std::str::from_utf8(data)?).into_bytes();
            output.hash = BlobHash::of(data);
            output.size = data.len() as u64;
        }
        anyhow::ensure!(
            data.len() as u64 <= ccache::MAX_ENTRY_FILE_BYTES,
            "relocated output too large"
        );
        total = total.saturating_add(data.len() as u64);
        anyhow::ensure!(
            total <= ccache::MAX_ENTRY_BYTES,
            "relocated entry too large"
        );
    }
    let mut line_bytes = 0usize;
    for (_, line) in &mut entry.lines {
        *line = rewrite.stderr_line(line);
        line_bytes = line_bytes.saturating_add(line.len() + 1);
        anyhow::ensure!(
            line_bytes <= ccache::MAX_LINES_BYTES
                && line.len() <= crabfarm_compiler::artifacts::MAX_DIAGNOSTIC_LINE,
            "relocated diagnostics too large"
        );
    }
    entry.cache_paths = roots.to_vec();
    Ok((entry, files))
}

/// Send a cache entry the way an executor sends a finished job: `Started`,
/// every output file (`Output` + chunks), the recorded lines, `Exit { 0 }`.
/// The files come first, so the submitter has each one before the line that
/// announces it.
pub(crate) async fn replay_entry(
    link: &Link,
    entry: &Entry,
    files: &[Vec<u8>],
) -> anyhow::Result<()> {
    link.send(Message::Started).await?;
    for (o, data) in entry.outputs.iter().zip(files) {
        send_output(link, o.path.clone(), o.hash, data).await?;
    }
    for (stdout, line) in &entry.lines {
        let line = line.clone();
        link.send(if *stdout {
            Message::Stdout { line }
        } else {
            Message::Stderr { line }
        })
        .await?;
    }
    link.send(Message::Exit { code: 0 }).await
}

/// `Output` followed by its chunks; the submitter writes the file before it
/// sees any later frame.
async fn send_output(
    link: &Link,
    path: crate::proto::ClientPath,
    hash: BlobHash,
    data: &[u8],
) -> anyhow::Result<()> {
    link.send(Message::Output {
        path,
        hash,
        size: data.len() as u64,
    })
    .await?;
    for (offset, last, chunk) in cas::chunks(data) {
        link.send(Message::BlobChunk {
            hash,
            offset,
            last,
            data: chunk,
        })
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
