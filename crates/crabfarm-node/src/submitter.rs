//! Submitting side (DESIGN sections 4, 8, 10): serve the wrappers that talk to
//! this node over IPC. For each `Submit` the node decides where the job runs,
//! builds its inputs, runs it on a peer and applies the result, or hands the
//! wrapper a local slot.

mod cache;
mod compile_timing;
mod connection;
mod local_library;
mod outputs;
mod planning;
mod preparation;
mod remote;

pub(crate) use cache::{CACHE_ASK_CONCURRENCY, CACHE_FETCH_CONCURRENCY};
pub(crate) use connection::DialBackOutcome;
pub use outputs::{MAX_OUTPUT_BYTES, MAX_OUTPUT_FILES, output_allowed};
pub use remote::{PEER_FRAME_IDLE, UPLOAD_DEADLINE};

use crate::ccache;
use crate::link::Link;
use crate::node::{Node, lock};
use crate::proto::{ClientPath, JobSpec, LocalReason, Message};
use cache::{CacheCtx, Replay, stores_local_result};
use compile_timing::{CompileDestination, RemoteTiming};
use preparation::{PrepError, Prepared, covers_input};
use remote::{DoneInfo, RemoteEnd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// After a remote `Exit` the wrapper may still ask for a local retry.
const RETRY_WAIT: Duration = Duration::from_secs(60);

/// Everything `Submit` carries besides the spec.
pub struct SubmitInfo {
    pub produces: Vec<ClientPath>,
    pub outputs: Vec<ClientPath>,
    pub externs: Vec<ClientPath>,
    pub input: ClientPath,
    pub search_dirs: Vec<(String, ClientPath)>,
    pub link_libs: Vec<(String, String)>,
}

struct SubmissionGuard<'a> {
    node: &'a Node,
    live: &'a Liveness,
    produces: &'a [ClientPath],
    generation: u64,
}

impl Drop for SubmissionGuard<'_> {
    fn drop(&mut self) {
        lock(&self.node.depgraph).abandon_owned(self.produces, self.generation);
        self.node.note_disconnected(self.live);
    }
}

struct RunningGuard {
    node: Arc<Node>,
    remote: bool,
}

struct QueuedGuard(Arc<Node>);

impl QueuedGuard {
    fn new(node: &Arc<Node>) -> Self {
        node.queued_local.fetch_add(1, Ordering::Relaxed);
        node.status_changed();
        Self(node.clone())
    }
}

impl Drop for QueuedGuard {
    fn drop(&mut self) {
        self.0.queued_local.fetch_sub(1, Ordering::Relaxed);
        self.0.status_changed();
    }
}

impl RunningGuard {
    fn new(node: &Arc<Node>, remote: bool) -> RunningGuard {
        let c = if remote {
            &node.running_remote
        } else {
            &node.running_local
        };
        c.fetch_add(1, Ordering::Relaxed);
        node.status_changed();
        RunningGuard {
            node: node.clone(),
            remote,
        }
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        let c = if self.remote {
            &self.node.running_remote
        } else {
            &self.node.running_local
        };
        c.fetch_sub(1, Ordering::Relaxed);
        self.node.status_changed();
    }
}

/// What the node knows about the liveness of the work behind one `Submit`.
/// The keepalive to the wrapper is sent only while this says the job is alive,
/// so a wrapper never mistakes "the node is up" for "my job is progressing".
pub(crate) struct Liveness {
    job: std::sync::Mutex<Option<crate::proto::JobId>>,
    base: Instant,
    generation: std::sync::OnceLock<u64>,
    package_root: Option<std::path::PathBuf>,
    track_local_artifacts: bool,
    last_ms: AtomicU64,
    /// A remote attempt is in flight (waiting on a peer).
    remote: AtomicBool,
    remote_timing: std::sync::Mutex<RemoteTiming>,
    retried_result: AtomicBool,
    /// The wrapper was told to run rustc itself: nothing more to say to it.
    stopped: AtomicBool,
}

impl Liveness {
    pub(crate) fn new() -> Arc<Liveness> {
        Self::with_package_root(None)
    }

    fn with_package_root(package_root: Option<std::path::PathBuf>) -> Arc<Liveness> {
        Self::for_compiler(package_root, false)
    }

    fn for_compiler(
        package_root: Option<std::path::PathBuf>,
        track_local_artifacts: bool,
    ) -> Arc<Self> {
        Arc::new(Liveness {
            job: std::sync::Mutex::new(None),
            base: Instant::now(),
            generation: Default::default(),
            package_root,
            track_local_artifacts,
            last_ms: AtomicU64::new(0),
            remote: AtomicBool::new(false),
            remote_timing: Default::default(),
            retried_result: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        })
    }

    /// Progress of the peer: a frame came from it, or one went to it.
    fn touch(&self) {
        self.last_ms
            .store(self.base.elapsed().as_millis() as u64, Ordering::Release);
    }

    fn since_touch(&self) -> Duration {
        let last = self.last_ms.load(Ordering::Acquire);
        Duration::from_millis((self.base.elapsed().as_millis() as u64).saturating_sub(last))
    }

    /// Mark the start or end of a remote attempt.
    fn set_remote(&self, on: bool) {
        self.touch();
        self.remote.store(on, Ordering::Release);
    }

    /// Whether the wrapper should hear a keepalive now.
    fn keepalive_due(&self) -> bool {
        if self.stopped.load(Ordering::Acquire) {
            return false;
        }
        !self.remote.load(Ordering::Acquire) || self.since_touch() < PEER_FRAME_IDLE
    }
}

/// Marks a remote attempt for the length of its scope.
struct RemoteScope<'a>(&'a Liveness);

impl<'a> RemoteScope<'a> {
    fn new(live: &'a Liveness) -> Self {
        live.set_remote(true);
        RemoteScope(live)
    }
}

impl Drop for RemoteScope<'_> {
    fn drop(&mut self) {
        self.0.set_remote(false);
    }
}

/// True when `path` lies under one of the configured prefixes.
pub fn under_prefix(prefixes: &[String], path: &ClientPath) -> bool {
    prefixes
        .iter()
        .filter_map(|p| ClientPath::parse(path.style, p))
        .any(|p| path.starts_with(&p))
}

impl Node {
    // ------------------------------------------------------------- IPC loop

    /// Serve one authenticated IPC connection.
    pub async fn handle_ipc(self: Arc<Self>, mut link: Link) {
        while let Some(m) = link.recv().await {
            match m {
                Message::RunMachineTest { peer, reverse } => {
                    self.respond_machine_test(link, peer, reverse).await;
                    return;
                }
                Message::QueryActivity => {
                    let jobs = lock(&self.activity).snapshot();
                    if link.send(Message::RecentActivity { jobs }).await.is_err() {
                        break;
                    }
                }
                Message::ReloadSettings => {
                    let node = self.clone();
                    let result = self.tasks.blocking(move || node.reload_settings()).await;
                    let reply = if matches!(result, Ok(Ok(()))) {
                        Message::SettingsReloaded
                    } else {
                        Message::Error {
                            message:
                                "Settings could not be reloaded; the active settings were retained."
                                    .into(),
                        }
                    };
                    if link.send(reply).await.is_err() {
                        break;
                    }
                }
                Message::QueryStatus => {
                    let reply = Message::FarmStatus {
                        local: self.own_status(),
                        peers: self.peer_infos_for_status(),
                        counters: self.counters_snapshot(),
                    };
                    if link.send(reply).await.is_err() {
                        break;
                    }
                }
                Message::Shutdown => {
                    // The sender is authenticated by the IPC token, which only
                    // the owner of the data directory can read.
                    tracing::info!("stop requested over local IPC");
                    self.shutdown.cancel();
                    break;
                }
                Message::QueueLocal {
                    job_id,
                    crate_name,
                    reason,
                } => {
                    self.handle_local_compiler(&mut link, job_id, crate_name, reason, None)
                        .await;
                    break;
                }
                Message::TrackLocalLibrary {
                    job_id,
                    crate_name,
                    produces,
                    externs,
                } => {
                    if !local_library::valid_plan(&produces, &externs) {
                        break;
                    }
                    self.handle_local_compiler(
                        &mut link,
                        job_id,
                        crate_name,
                        LocalReason::Incremental,
                        Some((produces, externs)),
                    )
                    .await;
                    break;
                }
                Message::Submit {
                    spec,
                    rustc: _,
                    produces,
                    outputs,
                    externs,
                    input,
                    search_dirs,
                    link_libs,
                    force_local,
                } => {
                    let info = SubmitInfo {
                        produces,
                        outputs,
                        externs,
                        input,
                        search_dirs,
                        link_libs,
                    };
                    // The wrapper tells a busy node from a dead one by these
                    // (CF-19). Input collection, a wait for a peer or for a local
                    // slot can all take a while without any other frame.
                    //
                    // Not blindly: while a peer runs the job, a keepalive means
                    // "the job is alive" (a frame came from the peer in the last
                    // 30 s), so a dead peer reaches the wrapper's own fallback
                    // instead of being papered over (CF-25).
                    let live = Liveness::with_package_root(
                        preparation::env_path(&spec, "CARGO_MANIFEST_DIR").map(|p| p.to_local()),
                    );
                    *lock(&live.job) = Some(spec.job_id);
                    lock(&self.activity).push(crate::proto::JobActivity {
                        job_id: spec.job_id,
                        crate_name: crate::proto::log_safe(&spec.crate_name),
                        started_unix_ms: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as u64,
                        elapsed_ms: 0,
                        destination: None,
                        state: crate::proto::JobState::Queued,
                        local_reason: None,
                    });
                    let gate = live.clone();
                    let _ticker = link
                        .keepalive_ticker(crate::ipc::KEEPALIVE_INTERVAL, move || {
                            gate.keepalive_due()
                        });
                    self.handle_submit(&mut link, spec, info, force_local, &live)
                        .await;
                    break;
                }
                _ => break,
            }
        }
        link.close().await;
    }

    // --------------------------------------------------------------- submit

    fn note_activity(&self, live: &Liveness, update: impl FnOnce(&mut crate::proto::JobActivity)) {
        if let Some(id) = *lock(&live.job) {
            lock(&self.activity).update(id, |job| {
                job.elapsed_ms = live.base.elapsed().as_millis() as u64;
                update(job);
            });
        }
    }

    fn note_disconnected(&self, live: &Liveness) {
        self.note_activity(live, |job| {
            if matches!(
                job.state,
                crate::proto::JobState::Queued | crate::proto::JobState::Running
            ) {
                job.state = crate::proto::JobState::Disconnected;
            }
        });
    }

    async fn finish_dependencies(&self, info: &SubmitInfo, live: &Liveness, success: bool) {
        let Some(&generation) = live.generation.get() else {
            return;
        };
        if !success {
            lock(&self.depgraph).abandon_owned(&info.produces, generation);
        } else if !info.produces.is_empty() {
            let paths = info.produces.clone();
            let max_bytes = if live.track_local_artifacts {
                crate::inputs::MAX_FILE
            } else {
                u64::MAX
            };
            if let Ok(completion) = self
                .tasks
                .blocking(move || crate::depgraph::Completion::collect_bounded(&paths, max_bytes))
                .await
            {
                lock(&self.depgraph).complete_owned(generation, completion);
            }
        }
    }

    async fn handle_submit(
        self: &Arc<Self>,
        wrapper: &mut Link,
        spec: JobSpec,
        info: SubmitInfo,
        force_local: bool,
        live: &Liveness,
    ) {
        // Keep one input policy for this submission, including queued preparation.
        let proc_macro_policy = self.settings().proc_macro_policy;
        let generation = lock(&self.depgraph).begin_owned(&info.produces, &info.externs);
        let _ = live.generation.set(generation);
        let _submission = SubmissionGuard {
            node: self,
            live,
            produces: &info.produces,
            generation,
        };
        if force_local {
            // The wrapper knows a variable this crate reads is not forwarded
            // (CF-18): no peer is tried, no inputs are collected, and nothing
            // of this run may enter the compile cache (the variable is not in
            // its key).
            self.local_phase(wrapper, LocalReason::EnvDependency, &info, live, None)
                .await;
            return;
        }
        // Compile cache (DESIGN section 16): the inputs are collected before
        // anything else, because the key needs their hashes, and a hit is the
        // cheapest way to run the job.
        let mut prepared: Option<Result<Prepared, PrepError>> = None;
        let mut ctx: Option<Arc<CacheCtx>> = None;
        // Only a job the cache can use is prepared here (a target given as a
        // file is never cached): everything else is prepared by `plan`, and
        // only when a peer looks better than a free local slot.
        if !spec.no_retain
            && self.cache_enabled()
            && !self.paths_forbid_cache(&spec, &info)
            && self.target_cacheable(&spec).await
        {
            let r = self
                .prepare(spec.clone(), &info, false, proc_macro_policy)
                .await;
            if matches!(r, Err(PrepError::StrictProcMacro)) {
                // No cache context: skip both replay and storing the local run.
                let reason = self.note_strict_proc_macro(&spec.crate_name);
                self.local_phase(wrapper, reason, &info, live, None).await;
                return;
            }
            if let Ok(p) = &r
                && covers_input(&p.spec, &info.input)
                && !ccache::target_is_file(&p.spec.target)
            {
                ctx = Some(Arc::new(CacheCtx {
                    key: ccache::cache_key(&p.spec),
                    local_ok: p.macros.is_empty(),
                    spec: p.spec.clone(),
                }));
            }
            prepared = Some(r);
        }
        if let Some(c) = &ctx
            && self.try_cache(wrapper, &info, c, live).await
        {
            return;
        }
        // Under pressure keep looking for newly available remote capacity,
        // rather than committing a remote-eligible job to a blocked local run.
        if self.settings().build_mode == crate::config::BuildMode::Adaptive {
            let _queued = QueuedGuard::new(self);
            loop {
                let changed = self.settings_changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let settings = self.settings();
                if settings.build_mode != crate::config::BuildMode::Adaptive
                    || !self.peer_views(&spec).0.is_empty()
                    || (self.local_sem.available_permits() > 0
                        && self.resources_allow_start(&settings, Instant::now()))
                {
                    break;
                }
                tokio::select! {
                    _ = changed => {},
                    _ = tokio::time::sleep(crate::resources::SAMPLE_INTERVAL) => {},
                    _ = wrapper.recv() => {
                        return;
                    },
                    _ = self.shutdown.cancelled() => return,
                }
            }
        }
        let plan = match self.plan(spec, &info, prepared, proc_macro_policy).await {
            Ok(p) => p,
            Err(reason) => {
                self.local_phase(wrapper, reason, &info, live, ctx.as_deref())
                    .await;
                return;
            }
        };
        match self
            .run_remote(wrapper, &plan, &info, ctx.is_some(), live)
            .await
        {
            RemoteEnd::Done(done) => {
                self.after_done(wrapper, &info, live, ctx.as_deref(), done, None)
                    .await;
            }
            RemoteEnd::Fallback(why) => {
                self.time_remote(live, false);
                // Info, not debug: a fallback is counted and its reason is what
                // anyone investigating `RemoteFailed` needs (CF-27).
                tracing::info!(
                    crate_name = plan.spec.crate_name.as_str(),
                    "remote job failed: {why}"
                );
                self.count("remote_failed", 1);
                self.local_phase(
                    wrapper,
                    LocalReason::RemoteFailed,
                    &info,
                    live,
                    ctx.as_deref(),
                )
                .await;
            }
            RemoteEnd::WrapperGone => {
                self.time_remote(live, false);
                tracing::debug!(
                    crate_name = plan.spec.crate_name.as_str(),
                    "the wrapper went local, outputs of the remote job dropped"
                );
                self.count("wrapper_gone", 1);
            }
            RemoteEnd::Retry(reason) => {
                self.time_remote(live, false);
                self.count("remote_failed", 1);
                self.local_phase(wrapper, reason, &info, live, ctx.as_deref())
                    .await;
            }
            RemoteEnd::Tainted => {
                self.time_remote(live, false);
                tracing::info!(
                    crate_name = plan.spec.crate_name.as_str(),
                    "remote output embeds the sandbox path, rerunning locally"
                );
                self.local_phase(
                    wrapper,
                    LocalReason::SandboxPathInOutput,
                    &info,
                    live,
                    ctx.as_deref(),
                )
                .await;
            }
        }
    }

    /// Keep staging alive until the wrapper acknowledges publication or asks
    /// for a local retry. A disconnect is never acceptance.
    async fn after_done(
        self: &Arc<Self>,
        wrapper: &mut Link,
        info: &SubmitInfo,
        live: &Liveness,
        ctx: Option<&CacheCtx>,
        done: DoneInfo,
        hit: Option<Replay>,
    ) {
        if hit.is_none() && done.code != 0 {
            self.count("remote_exit_nonzero", 1);
            tracing::info!(code = done.code, "remote rustc exited unsuccessfully");
        }
        let answer = tokio::time::timeout(RETRY_WAIT, wrapper.recv_checked()).await;
        if hit.is_none() {
            self.time_remote(
                live,
                done.code == 0 && matches!(answer, Ok(Ok(Some(Message::ResultAccepted)))),
            );
        }
        match answer {
            Ok(Ok(Some(Message::RetryLocal { reason }))) => {
                // It waits for a slot now and needs to hear that we live.
                live.stopped.store(false, Ordering::Release);
                if let (Some(ctx), Some(replay)) = (ctx, hit) {
                    self.reject_replay(ctx, replay).await;
                }
                self.local_phase(wrapper, reason, info, live, ctx).await;
            }
            Ok(Ok(Some(Message::ResultAccepted))) if done.code == 0 => {
                self.finish_dependencies(info, live, true).await;
                self.note_activity(live, |job| job.state = crate::proto::JobState::Succeeded);
                if hit.is_none() {
                    self.count("remote_ok", 1);
                    if let Some(elapsed) = done.compile_elapsed {
                        self.record_compile_timing(CompileDestination::Remote, live, elapsed)
                            .await;
                    }
                }
                match hit {
                    Some(Replay::Local(_)) => self.count("cache_hit_local", 1),
                    Some(Replay::Farm) => self.count("cache_hit_farm", 1),
                    None => {}
                }
                if hit.is_some() {
                    if ctx.is_some_and(|c| c.spec.shared_cache) {
                        self.count("cache_hit_shared", 1);
                    }
                    self.count("cache_bytes_saved", done.bytes);
                }
                // A local hit is stored already; everything else is new here.
                if !matches!(hit, Some(Replay::Local(_)))
                    && let (Some(c), Some(cap)) = (ctx, done.capture)
                {
                    self.store_result(&c.spec, cap).await;
                }
            }
            _ => {
                self.note_activity(live, |job| job.state = crate::proto::JobState::Disconnected);
                self.count("wrapper_gone", 1);
            }
        }
    }

    /// Wait for a local slot (FIFO), hand it to the wrapper, and wait until its
    /// rustc is done.
    async fn local_phase(
        self: &Arc<Self>,
        wrapper: &mut Link,
        reason: LocalReason,
        info: &SubmitInfo,
        live: &Liveness,
        ctx: Option<&CacheCtx>,
    ) {
        self.count_local(reason);
        self.note_activity(live, |job| {
            job.destination = Some(crate::proto::JobDestination::Local);
            job.local_reason = Some(reason);
            job.state = crate::proto::JobState::Queued;
        });
        let queued = QueuedGuard::new(self);
        let queued_at = Instant::now();
        let admission = async {
            // A separate FIFO head lock keeps resource waits from admitting a
            // burst when several Cargo invocations share this node.
            let _head = self.resources.admission.lock().await;
            loop {
                self.local_sem.wait_until_available().await;
                let changed = self.settings_changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let now = Instant::now();
                {
                    let settings = lock(&self.live_settings);
                    if self.resources_allow_start(&settings, now) {
                        if let Some(permit) = self.local_sem.try_acquire() {
                            if settings.build_mode == crate::config::BuildMode::Adaptive {
                                *lock(&self.resources.last_start) = Some(now);
                            }
                            break Some((permit, RunningGuard::new(self, false)));
                        }
                        // A reload lowered capacity while this job was waking up.
                        continue;
                    }
                }
                tokio::select! {
                    _ = changed => {},
                    _ = tokio::time::sleep(crate::resources::SAMPLE_INTERVAL) => {},
                }
            }
        };
        let permit = tokio::select! {
            permit = admission => permit,
            _ = wrapper.recv() => None,
            _ = self.shutdown.cancelled() => None,
        };
        drop(queued);
        self.time_since("local_queue", queued_at);
        let Some((permit, running)) = permit else {
            return;
        };
        self.note_activity(live, |job| job.state = crate::proto::JobState::Running);
        // Stop keepalives BEFORE sending `RunLocal` so no keepalive frame can
        // race onto the socket behind `RunLocal` and cause a Windows TCP reset
        // when the wrapper closes after `LocalDone` (CF-44).
        live.stopped.store(true, Ordering::Release);
        let compile_started = Instant::now();
        if wrapper.send(Message::RunLocal { reason }).await.is_err() {
            return;
        }
        // Files older than this are not outputs of this run.
        let started = std::time::SystemTime::now();
        let mut capture = None;
        let elapsed = loop {
            match wrapper.recv().await {
                Some(Message::LocalDone {
                    code, capture: c, ..
                }) => {
                    capture = c;
                    let elapsed = compile_started.elapsed();
                    self.note_activity(live, |job| {
                        job.state = if code == 0 {
                            crate::proto::JobState::Succeeded
                        } else {
                            crate::proto::JobState::Failed
                        }
                    });
                    let stage = if matches!(
                        reason,
                        LocalReason::RemoteFailed
                            | LocalReason::RemoteCompileErrorRetry
                            | LocalReason::SandboxPathInOutput
                    ) || live.retried_result.load(Ordering::Relaxed)
                    {
                        "local_retry"
                    } else {
                        "local_compiler"
                    };
                    self.time_stage(stage, elapsed);
                    break (code == 0).then_some(elapsed);
                }
                Some(Message::LocalArtifact { path }) if live.track_local_artifacts => {
                    if info.produces.contains(&path)
                        && let Some(&generation) = live.generation.get()
                    {
                        let node = self.clone();
                        let _ = self
                            .tasks
                            .blocking(move || {
                                let evidence = crate::depgraph::Completion::collect_bounded(
                                    &[path],
                                    crate::inputs::MAX_FILE,
                                );
                                lock(&node.depgraph).announce_owned(generation, evidence);
                            })
                            .await;
                    }
                    if wrapper.send(Message::LocalArtifactChecked).await.is_err() {
                        break None;
                    }
                }
                Some(_) => continue,
                None => break None,
            }
        };
        let ok = elapsed.is_some();
        drop(permit);
        drop(running);
        self.finish_dependencies(info, live, ok).await;
        if let Some(elapsed) = elapsed {
            self.record_compile_timing(CompileDestination::Local, live, elapsed)
                .await;
        }
        if ok && let (Some(c), Some(cap)) = (ctx, capture) {
            if c.local_ok && stores_local_result(reason) {
                self.store_local(c, info, cap, started).await;
            } else {
                // Either a proc macro ran here and may have read files the key
                // does not cover (only a remote result is kept, section 16),
                // or the crate needed something the job did not carry.
                self.count("cache_local_skipped", 1);
            }
        }
    }
}

#[cfg(test)]
mod tests;
