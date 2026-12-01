//! One node-owned cleanup worker; retries are deduplicated and bounded.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    paths: HashMap<PathBuf, (u32, Instant)>,
    stopping: bool,
}
pub struct Cleanup {
    shared: Arc<(Mutex<State>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

fn remove(path: &Path) -> bool {
    let result = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    result.is_ok() || !path.exists()
}

impl Cleanup {
    pub fn new() -> anyhow::Result<Self> {
        let shared = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let s = shared.clone();
        let worker = std::thread::Builder::new()
            .name("crabfarm-cleanup".into())
            .spawn(move || {
                let (lock, wake) = &*s;
                loop {
                    let mut state = crate::node::lock(lock);
                    let now = Instant::now();
                    let stopping = state.stopping;
                    let due: Vec<_> = state
                        .paths
                        .iter()
                        .filter(|(_, (_, next))| stopping || *next <= now)
                        .map(|(p, _)| p.clone())
                        .collect();
                    for path in due {
                        // Serialize removal with duplicate admission. No other worker
                        // can retry this path after a successful removal.
                        if remove(&path) {
                            state.paths.remove(&path);
                            continue;
                        }
                        let (attempt, next) = state.paths.get_mut(&path).unwrap();
                        *attempt += 1;
                        *next = now
                            + Duration::from_secs(
                                (1u64 << attempt.saturating_sub(1).min(5)).min(30),
                            );
                        if stopping || *attempt >= 20 {
                            tracing::error!(
                                "job directory cleanup incomplete; startup sweep will retry"
                            );
                            state.paths.remove(&path);
                        }
                    }
                    if stopping {
                        return;
                    }
                    let wait = state
                        .paths
                        .values()
                        .map(|(_, next)| next.saturating_duration_since(Instant::now()))
                        .min()
                        .unwrap_or(Duration::from_secs(30));
                    let _ = wake
                        .wait_timeout(state, wait)
                        .unwrap_or_else(|e| e.into_inner());
                }
            })?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub fn request(&self, path: PathBuf) {
        let (lock, wake) = &*self.shared;
        let mut state = crate::node::lock(lock);
        if state.stopping {
            return;
        }
        if state.paths.len() >= 10_000 && !state.paths.contains_key(&path) {
            tracing::error!("cleanup queue full; startup sweep will retry");
            return;
        }
        state.paths.entry(path).or_insert((0, Instant::now()));
        wake.notify_one();
    }

    pub fn finish(&mut self) {
        let (lock, wake) = &*self.shared;
        crate::node::lock(lock).stopping = true;
        wake.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_requests_are_drained_before_owner_exits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("job");
        std::fs::create_dir(&path).unwrap();
        let mut cleanup = Cleanup::new().unwrap();
        for _ in 0..100 {
            cleanup.request(path.clone());
        }
        cleanup.finish();
        assert!(!path.exists());
        assert!(crate::node::lock(&cleanup.shared.0).paths.is_empty());
    }
}
