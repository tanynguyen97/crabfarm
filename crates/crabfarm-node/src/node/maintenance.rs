//! Persistent caches, eviction and reachability housekeeping.

use super::{Node, lock};
use crate::ipc;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

impl Node {
    pub(crate) fn start_cache_maintenance(self: &Arc<Self>) {
        let node = self.clone();
        self.tasks.spawn(async move {
            loop {
                tokio::select! {
                    _ = node.shutdown.cancelled() => return,
                    _ = node.cache_maintenance.notified() => {},
                    _ = tokio::time::sleep(Duration::from_secs(600)) => {},
                }
                let worker = node.clone();
                let _ = node.tasks.blocking(move || worker.evict_caches()).await;
            }
        });
    }

    pub(crate) fn evict_caches(&self) {
        if let Err(e) = self.prune_retained() {
            tracing::warn!("remote workspace eviction failed: {e:#}");
        }
        let settings = self.settings();
        let input_limit = if settings.retain_blobs {
            settings.cache_max_gb.saturating_mul(1 << 30)
        } else {
            0
        };
        if let Err(e) = self.store.evict_to(input_limit) {
            tracing::warn!("blob store eviction failed: {e:#}");
        }
        if let Some(cache) = self.cache_store()
            && let Err(e) = cache.evict_to_with_age(
                settings.cache_entries_max_gb.saturating_mul(1 << 30),
                (settings.cache_max_age_days != 0).then(|| {
                    Duration::from_secs(settings.cache_max_age_days.saturating_mul(86400))
                }),
            )
        {
            tracing::warn!("compile cache eviction failed: {e:#}");
        }
    }

    // ------------------------------------------------------------ housekeeping

    /// Write the caches that survive a restart through a persistence-only context.
    pub fn persist(&self) {
        self.persistence_context().persist();
    }

    fn persistence_context(&self) -> PersistenceContext {
        PersistenceContext {
            data_dir: self.data_dir.clone(),
            depgraph: self.depgraph.clone(),
            hashes: self.hashes.clone(),
        }
    }

    pub(super) async fn housekeeping(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        // Wrappers that found this node silent skip it for a few minutes; a
        // node that is running and answering says so soon (CF-25).
        let mut alive = tokio::time::interval(Duration::from_secs(5));

        loop {
            tokio::select! {
                _ = self.shutdown.cancelled() => return,
                _ = alive.tick() => {
                    ipc::clear_unresponsive(&self.data_dir);
                    continue;
                }
                _ = tick.tick() => {}
            }

            // Re-probe online peers stuck in `Reach::Failing` once their pause
            // has elapsed so `status` and `doctor` recover without needing a
            // new build (CF-40).
            for (id, guard) in self.peer_registry().probes_due(Instant::now()) {
                self.tasks
                    .spawn(self.clone().probe_peer_with_guard(id, guard));
            }
            let persistence = self.persistence_context();
            let _ = self.tasks.blocking(move || persistence.persist()).await;
        }
    }
}

/// Persistence cannot schedule jobs, publish settings or alter peer lifecycle.
struct PersistenceContext {
    data_dir: PathBuf,
    depgraph: Arc<Mutex<crate::depgraph::DepGraph>>,
    hashes: Arc<Mutex<crate::inputs::HashCache>>,
}

impl PersistenceContext {
    fn persist(&self) {
        let snapshot = lock(&self.depgraph).persistence_snapshot();
        if let Some((revision, mut snapshot)) = snapshot {
            match snapshot.save(&self.data_dir.join("depgraph.bin")) {
                Ok(()) => lock(&self.depgraph).mark_saved(revision),
                Err(e) => tracing::warn!("could not save the dependency graph: {e:#}"),
            }
        }
        let mut hashes = lock(&self.hashes);
        // A cache this big no longer pays for itself; start over.
        if hashes.entries.len() > 500_000 {
            hashes.entries.clear();
        }
        let snapshot = hashes.clone();
        drop(hashes);
        match postcard::to_stdvec(&snapshot) {
            Ok(bytes) => {
                let tmp = self.data_dir.join("hashcache.bin").with_extension("tmp");
                if std::fs::write(&tmp, bytes)
                    .and_then(|_| std::fs::rename(&tmp, self.data_dir.join("hashcache.bin")))
                    .is_err()
                {
                    tracing::warn!("could not save the hash cache");
                }
            }
            Err(e) => tracing::warn!("could not encode the hash cache: {e}"),
        }
    }
}
