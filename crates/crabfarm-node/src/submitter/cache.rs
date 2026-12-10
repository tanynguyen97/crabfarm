//! Compile-cache policy, replay, storage and farm lookup.

use super::preparation::env_path;
use super::remote::{RemoteEnd, Source};
use super::{Liveness, SubmitInfo, under_prefix};
use crate::ccache::{self, CacheKey, Captured, Entry, EntryOutput};
use crate::link::Link;
use crate::node::{Node, lock};
use crate::proto::{BlobHash, JobSpec, LocalReason, NodeId};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Asking the farm for a cache entry (DESIGN section 16): the whole ask, the
/// peers asked, asks in flight, and the pause for a peer that did not answer.
pub(super) const CACHE_ASK_DEADLINE: Duration = Duration::from_millis(300);
pub(super) const CACHE_ASK_PEERS: usize = 8;
pub(crate) const CACHE_ASK_CONCURRENCY: usize = 16;
/// Entry downloads started at once, and how long one may wait to connect.
pub(crate) const CACHE_FETCH_CONCURRENCY: usize = 4;
pub(super) const CACHE_FETCH_CONNECT: Duration = Duration::from_secs(3);
pub(super) const CACHE_SLOW_PAUSE: Duration = Duration::from_secs(30);

/// Whose cache a hit came from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    Local,
    Farm,
}

pub(super) enum Replay {
    Local(Box<Entry>),
    Farm,
}

/// A farm replay owns download capacity from connection through transfer.
/// Dropping an unused fetch closes its link and releases capacity together.
pub(crate) struct FarmFetch {
    link: Link,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

/// A job whose result may enter the compile cache: its key and the spec the
/// key was made from (with the inputs).
pub(super) struct CacheCtx {
    pub(super) key: CacheKey,
    pub(super) spec: JobSpec,
    /// A LOCAL run's result of this crate may be stored (DESIGN section 16).
    /// True only when no proc macro is in the crate's `--extern` closure:
    /// rustc then reads only what the key covers (the dep-info is checked
    /// before storing, the variables by the wrapper). A proc macro is native
    /// code that can read any file, so with one in the closure only a REMOTE
    /// result is kept, because the peer's sandbox held nothing but the
    /// shipped inputs.
    pub(super) local_ok: bool,
}

/// Whether the result of a local run is kept for the compile cache, by the
/// reason it ran locally. A crate that failed on a peer but built here, or
/// whose result the wrapper rejected, depends on something the job did not
/// carry (a file outside the package directory read by a proc macro, a
/// variable): exactly the crates the cache must not hold (DESIGN section 16).
pub(super) fn stores_local_result(reason: LocalReason) -> bool {
    !matches!(
        reason,
        LocalReason::RemoteCompileErrorRetry | LocalReason::EnvDependency
    )
}

impl Node {
    pub(crate) fn cache_enabled(&self) -> bool {
        self.active_cache().is_some()
    }

    /// Only a built-in target is cached: a target specification file (or any
    /// custom name) has content the key does not see (CF-28 R2). Asks the
    /// job's toolchain once for `--print target-list`.
    pub(super) async fn target_cacheable(self: &Arc<Self>, spec: &JobSpec) -> bool {
        if spec.link_profile.is_some() {
            return false;
        }
        let (node, id, target) = (self.clone(), spec.toolchain.clone(), spec.target.clone());
        self.tasks
            .blocking(move || node.toolchains.is_builtin_target(&id, &target))
            .await
            .unwrap_or(false)
    }

    /// `local_only` and `sensitive` paths never enter the cache, in either
    /// direction (DESIGN sections 10 and 16).
    pub(super) fn paths_forbid_cache(&self, spec: &JobSpec, info: &SubmitInfo) -> bool {
        let manifest = env_path(spec, "CARGO_MANIFEST_DIR");
        let mut roots = vec![&info.input];
        roots.extend(manifest.as_ref());
        roots
            .iter()
            .any(|p| under_prefix(&self.cfg.local_only, p) || under_prefix(&self.cfg.sensitive, p))
    }

    /// Look the job up in this node's cache, then in the farm's. True when a
    /// hit answered the wrapper (it may still ask for a local run afterwards).
    pub(super) async fn try_cache(
        self: &Arc<Self>,
        wrapper: &mut Link,
        info: &SubmitInfo,
        ctx: &Arc<CacheCtx>,
        live: &Liveness,
    ) -> bool {
        if ctx.spec.shared_cache {
            let mut spec = ctx.spec.clone();
            spec.shared_cache = false;
            let exact = Arc::new(CacheCtx {
                key: ccache::cache_key(&spec),
                spec,
                local_ok: ctx.local_ok,
            });
            if self.try_cache_key(wrapper, info, &exact, live).await {
                return true;
            }
        }
        if self.try_cache_key(wrapper, info, ctx, live).await {
            return true;
        }
        if !ctx.spec.no_retain && self.cache_enabled() {
            self.count("cache_miss", 1);
        }
        false
    }

    async fn try_cache_key(
        self: &Arc<Self>,
        wrapper: &mut Link,
        info: &SubmitInfo,
        ctx: &Arc<CacheCtx>,
        live: &Liveness,
    ) -> bool {
        if ctx.spec.no_retain || !self.cache_enabled() {
            return false;
        }
        let node = self.clone();
        let key = ctx.key;
        let lookup = Instant::now();
        let local = self
            .tasks
            .blocking(move || {
                let cc = node.active_cache()?;
                let e = cc.lookup(&key)?;
                // Everything is read and verified before the first frame goes out.
                match cc.load(&e) {
                    Ok(files) => Some((e, files)),
                    Err(err) => {
                        tracing::info!("cache entry unusable, running normally: {err:#}");
                        cc.forget(&key, &e);
                        node.count("cache_corrupt", 1);
                        None
                    }
                }
            })
            .await
            .ok()
            .flatten();
        let local = local.and_then(|(entry, files)| {
            let original = entry.clone();
            crate::executor::relocate_entry(entry, files, &ctx.spec.cache_paths)
                .ok()
                .map(|(entry, files)| (original, entry, files))
        });
        self.time_since("cache_lookup", lookup);
        if let Some((original, entry, files)) = local {
            let replay = Instant::now();
            let (a, b) = tokio::io::duplex(1 << 20);
            let feeder = self.tasks.spawn(async move {
                let link = Link::new(crate::transport::FramedConn::new(a));
                let _ = crate::executor::replay_entry(&link, &entry, &files).await;
                link.close().await;
            });
            let link = Link::new(crate::transport::FramedConn::new(b));
            let end = self
                .drive_remote(
                    wrapper,
                    link,
                    &ctx.spec,
                    info,
                    Source::Cache(Origin::Local),
                    false,
                    live,
                )
                .await;
            self.time_since("cache_replay", replay);
            feeder.abort();
            let _ = feeder.await;
            if self
                .finish_hit(
                    wrapper,
                    info,
                    live,
                    ctx,
                    end,
                    Replay::Local(Box::new(original)),
                )
                .await
            {
                return true;
            }
        }
        let lookup = Instant::now();
        let farm = if self.cache_enabled() {
            let found = self.farm_lookup(&ctx.key).await;
            self.time_since("cache_lookup", lookup);
            found
        } else {
            None
        };
        if let Some(FarmFetch { link, _permit }) = farm {
            let replay = Instant::now();
            let end = self
                .drive_remote(
                    wrapper,
                    link,
                    &ctx.spec,
                    info,
                    Source::Cache(Origin::Farm),
                    true,
                    live,
                )
                .await;
            // Transfer is over. Wrapper acceptance or a local retry must not
            // occupy download capacity after the peer connection is closed.
            drop(_permit);
            self.time_since("cache_replay", replay);
            if self
                .finish_hit(wrapper, info, live, ctx, end, Replay::Farm)
                .await
            {
                return true;
            }
        }
        tracing::debug!(crate_name = ctx.spec.crate_name.as_str(), "cache miss");
        false
    }

    /// After a replay: true when the wrapper was answered (or is gone).
    pub(super) async fn finish_hit(
        self: &Arc<Self>,
        wrapper: &mut Link,
        info: &SubmitInfo,
        live: &Liveness,
        ctx: &CacheCtx,
        end: RemoteEnd,
        replay: Replay,
    ) -> bool {
        match end {
            RemoteEnd::Done(done) => {
                self.after_done(wrapper, info, live, Some(ctx), done, Some(replay))
                    .await;
                true
            }
            RemoteEnd::Retry(reason) => {
                self.reject_replay(ctx, replay).await;
                self.local_phase(wrapper, reason, info, live, Some(ctx))
                    .await;
                true
            }
            RemoteEnd::WrapperGone => {
                self.count("wrapper_gone", 1);

                true
            }
            RemoteEnd::Fallback(why) => {
                // Nothing is applied before every frame is known good, so the
                // job simply runs the normal way.
                tracing::info!(
                    crate_name = ctx.spec.crate_name.as_str(),
                    "cache entry not used: {why}"
                );
                self.count("cache_error", 1);
                self.note_activity(live, |job| {
                    job.destination = None;
                    job.state = crate::proto::JobState::Queued;
                });
                false
            }
            RemoteEnd::Tainted => {
                self.note_activity(live, |job| {
                    job.destination = None;
                    job.state = crate::proto::JobState::Queued;
                });
                false
            }
        }
    }

    pub(super) async fn reject_replay(self: &Arc<Self>, ctx: &CacheCtx, replay: Replay) {
        self.count("cache_rejected", 1);
        if let Replay::Local(original) = replay {
            let (node, key) = (self.clone(), ctx.key);
            let _ = self
                .tasks
                .blocking(move || {
                    if node
                        .cache_store()
                        .is_some_and(|cc| cc.forget_current(&key, &original))
                    {
                        node.count("cache_rejected_removed", 1);
                    }
                })
                .await;
        }
    }

    /// Store what a LOCAL rustc run left behind. Only when the inputs are still
    /// what the key says (the user may have saved a file while rustc ran).
    pub(super) async fn store_local(
        self: &Arc<Self>,
        ctx: &CacheCtx,
        info: &SubmitInfo,
        capture: crate::proto::LocalCapture,
        started: std::time::SystemTime,
    ) {
        if ctx.spec.no_retain {
            return;
        }
        let node = self.clone();
        let mut spec = ctx.spec.clone();
        spec.shared_cache = false;
        let key = ccache::cache_key(&spec);
        let produces = info.produces.clone();
        let stored = self
            .tasks
            .blocking(move || {
                let cc = node.active_cache()?;
                for i in &spec.inputs {
                    let now = lock(&node.hashes).hash(&i.path, &i.path.to_local()).ok()?;
                    if now.0 != i.hash {
                        return None;
                    }
                }
                let plain: Vec<String> = spec
                    .args
                    .iter()
                    .filter_map(|a| match a {
                        crate::proto::Arg::Plain(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                let extra = crabfarm_compiler::artifacts::extra_filename(&plain);
                let files = ccache::local_output_files(&spec, &produces, &extra, started)?;
                let mut outputs = Vec::new();
                let mut dep_info = None;
                let mut total = 0u64;
                if files.len() > ccache::MAX_ENTRY_FILES {
                    return None;
                }
                for f in files {
                    // What a replay could never carry is refused by its size,
                    // before a byte of it is read into memory (R7).
                    let room = ccache::MAX_ENTRY_BYTES
                        .saturating_sub(total)
                        .min(ccache::MAX_ENTRY_FILE_BYTES);
                    let data = ccache::read_capped(&f.to_local(), room)?;
                    total += data.len() as u64;
                    let hash = BlobHash::of(&data);
                    cc.put_blob(&hash, &data).ok()?;
                    let size = data.len() as u64;
                    if f.path.ends_with(".d") {
                        dep_info = String::from_utf8(data).ok();
                    }
                    outputs.push(EntryOutput {
                        path: f,
                        hash,
                        size,
                    });
                }
                let e = ccache::entry_from(
                    &spec,
                    &key,
                    Captured {
                        outputs,
                        lines: capture.lines,
                        dep_info,
                    },
                    ccache::Ccache::now(),
                )?;
                cc.store(&key, &e).ok()
            })
            .await
            .ok()
            .flatten();
        if stored.is_some() {
            self.count("cache_stored", 1);
        } else {
            tracing::debug!("cache: local result not stored");
        }
    }

    /// Ask the peers whether one of them holds the cache entry for `key`
    /// (DESIGN section 16): `CacheQuery` goes over each online peer's existing
    /// authenticated control connection (no new connection per question, so
    /// questions cannot use up the unauthenticated accept slots job connects
    /// need), at most [`crate::node::CACHE_ASKS_PER_PEER`] in flight to one
    /// peer, all within [`CACHE_ASK_DEADLINE`], at most [`CACHE_ASK_PEERS`]
    /// peers and [`CACHE_ASK_CONCURRENCY`] lookups in flight on this node. A
    /// peer that did not answer in time is not asked again for
    /// [`CACHE_SLOW_PAUSE`]. The first `CacheHave` wins; only then is a
    /// connection opened (at most [`CACHE_FETCH_CONCURRENCY`] at once) and
    /// returned with its download permit, ready for `CacheFetch`. The permit
    /// remains held until replay ends, including failure or cancellation.
    pub(crate) async fn farm_lookup(self: &Arc<Self>, key: &CacheKey) -> Option<FarmFetch> {
        if !self.cache_enabled() {
            return None;
        }
        let now = Instant::now();
        let peers = self.peers.cache_candidates(now, CACHE_ASK_PEERS);
        if peers.is_empty() {
            return None;
        }
        // No permit: the node is already asking a lot; this job is a miss.
        let permit = self.cache_ask_sem.clone().try_acquire_owned().ok()?;
        let deadline = tokio::time::Instant::now() + CACHE_ASK_DEADLINE;
        let mut set = tokio::task::JoinSet::new();
        for peer in &peers {
            let (me, peer, key) = (self.clone(), *peer, key.0);
            set.spawn(async move { (peer, me.cache_ask(peer, key, deadline).await) });
        }
        self.count("cache_farm_asks", peers.len() as u64);
        let mut answered: HashSet<NodeId> = HashSet::new();
        let mut holder: Option<NodeId> = None;
        while let Ok(Some(joined)) = tokio::time::timeout_at(deadline, set.join_next()).await {
            if let Ok((peer, Some(have))) = joined {
                answered.insert(peer);
                if have.is_some() {
                    holder = Some(peer);
                    break;
                }
            }
        }
        drop(set);
        drop(permit);
        if holder.is_none() {
            self.peers.mark_cache_slow(
                peers.iter().filter(|p| !answered.contains(p)).copied(),
                Instant::now() + CACHE_SLOW_PAUSE,
            );
        }
        let holder = holder?;
        // The download needs its own connection. A hit saves a compile, so it
        // may wait a moment for a place, but never for long.
        let deadline = tokio::time::Instant::now() + CACHE_FETCH_CONNECT;
        let permit =
            tokio::time::timeout_at(deadline, self.cache_fetch_sem.clone().acquire_owned())
                .await
                .ok()?
                .ok()?;
        let link = self.open_conn(holder, deadline).await?;
        Some(FarmFetch {
            link,
            _permit: permit,
        })
    }
}

#[cfg(test)]
mod tests;
