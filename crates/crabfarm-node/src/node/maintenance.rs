//! Persistent caches, eviction and reachability housekeeping.

use super::{Node, lock};
use crate::ipc;
use crate::proto::NodeId;
use std::path::PathBuf;
use std::sync::Arc;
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
            && let Err(e) = cache.evict_to(settings.cache_entries_max_gb.saturating_mul(1 << 30))
        {
            tracing::warn!("compile cache eviction failed: {e:#}");
        }
    }

    // ------------------------------------------------------------ housekeeping

    fn depgraph_path(&self) -> PathBuf {
        self.data_dir.join("depgraph.bin")
    }

    fn hashcache_path(&self) -> PathBuf {
        self.data_dir.join("hashcache.bin")
    }

    /// Write the caches that survive a restart.
    pub fn persist(&self) {
        if let Err(e) = lock(&self.depgraph).save(&self.depgraph_path()) {
            tracing::warn!("could not save the dependency graph: {e:#}");
        }
        let mut hashes = lock(&self.hashes);
        // A cache this big no longer pays for itself; start over.
        if hashes.entries.len() > 500_000 {
            hashes.entries.clear();
        }
        match postcard::to_stdvec(&*hashes) {
            Ok(bytes) => {
                let tmp = self.hashcache_path().with_extension("tmp");
                if std::fs::write(&tmp, bytes)
                    .and_then(|_| std::fs::rename(&tmp, self.hashcache_path()))
                    .is_err()
                {
                    tracing::warn!("could not save the hash cache");
                }
            }
            Err(e) => tracing::warn!("could not encode the hash cache: {e}"),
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
            let to_probe: Vec<NodeId> = {
                let now = Instant::now();
                let mut peers = lock(&self.peers);
                let mut ids = Vec::new();
                for (id, p) in peers.iter_mut() {
                    if p.begin_probe(now) {
                        ids.push(*id);
                    }
                }
                ids
            };
            for id in to_probe {
                self.tasks.spawn(self.clone().probe_peer(id));
            }
            let node = self.clone();
            let _ = self
                .tasks
                .blocking(move || {
                    node.persist();
                })
                .await;
        }
    }
}
