//! One policy for recording eligible remote results and exact/shared cache entries.
use super::Node;
use crate::{ccache, proto::JobSpec};
use std::sync::Arc;

impl Node {
    pub(crate) async fn store_result(self: &Arc<Self>, spec: &JobSpec, capture: ccache::Captured) {
        if spec.link_profile.is_some() {
            return;
        }
        if spec.no_retain {
            return;
        }
        let node = self.clone();
        let spec = spec.clone();
        let stored = self
            .tasks
            .blocking(move || {
                let cache = node.active_cache()?;
                let mut exact = spec.clone();
                exact.shared_cache = false;
                let key = ccache::cache_key(&exact);
                let entry =
                    ccache::entry_from(&exact, &key, capture.clone(), ccache::Ccache::now())?;
                cache.store(&key, &entry).ok()?;
                if spec.shared_cache {
                    let key = ccache::cache_key(&spec);
                    if let Some(entry) =
                        ccache::entry_from(&spec, &key, capture, ccache::Ccache::now())
                    {
                        cache.store(&key, &entry).ok()?;
                    }
                }
                Some(())
            })
            .await
            .ok()
            .flatten();
        if stored.is_some() {
            self.count("cache_stored", 1);
        }
    }
}
