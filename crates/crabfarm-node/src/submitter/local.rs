//! FIFO admission and completion for jobs the wrapper runs locally.

use super::{
    Liveness, RunningGuard, SubmitInfo,
    cache::{CacheCtx, stores_local_result},
    compile_timing::CompileDestination,
};
use crate::{
    link::Link,
    node::{Node, lock},
    proto::{LocalReason, Message},
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

pub(super) struct QueuedGuard(Arc<Node>);

impl QueuedGuard {
    pub(super) fn new(node: &Arc<Node>) -> Self {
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

impl Node {
    /// Wait for a local slot (FIFO), hand it to the wrapper, and wait until its
    /// rustc is done.
    pub(super) async fn local_phase(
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
                        self.note_local_tracking_disconnect(live);
                        break None;
                    }
                }
                Some(_) => continue,
                None => {
                    if live.track_local_artifacts {
                        self.note_local_tracking_disconnect(live);
                    }
                    break None;
                }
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
