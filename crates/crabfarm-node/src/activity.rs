//! Bounded metadata-only history of jobs submitted to or served by this node.
use crate::proto::{JobActivity, JobId};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    thread::JoinHandle,
    time::Duration,
};

pub const HISTORY_LIMIT: usize = 10_000;
const RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Default)]
pub struct History {
    jobs: Arc<Mutex<VecDeque<JobActivity>>>,
    changed: Option<mpsc::SyncSender<()>>,
    writer: Option<JoinHandle<()>>,
}

fn prune(jobs: &mut VecDeque<JobActivity>) {
    let cutoff = now_ms().saturating_sub(RETENTION_MS);
    jobs.retain(|job| job.started_unix_ms >= cutoff);
    jobs.truncate(HISTORY_LIMIT);
}

impl Drop for History {
    fn drop(&mut self) {
        self.changed.take();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

impl History {
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join("activity.json");
        if let Ok(metadata) = std::fs::metadata(&path) {
            anyhow::ensure!(
                metadata.len() <= 32 * 1024 * 1024,
                "job history exceeds size limit"
            );
        }
        let mut jobs: VecDeque<JobActivity> = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => VecDeque::new(),
            Err(error) => return Err(error.into()),
        };
        prune(&mut jobs);
        for job in &mut jobs {
            // Older cache replays reached success without recording a destination.
            // Local and remote execution always assigned one before succeeding.
            if job.destination.is_none()
                && job.state == crate::proto::JobState::Succeeded
                && job.local_reason.is_none()
            {
                job.destination = Some(crate::proto::JobDestination::Cache);
            }
            if matches!(
                job.state,
                crate::proto::JobState::Queued | crate::proto::JobState::Running
            ) {
                job.state = crate::proto::JobState::Disconnected;
            }
        }
        let jobs = Arc::new(Mutex::new(jobs));
        let shared = jobs.clone();
        let (changed, receiver) = mpsc::sync_channel(1);
        let writer = std::thread::Builder::new()
            .name("job-history".into())
            .spawn(move || {
                loop {
                    let disconnected = matches!(
                        receiver.recv_timeout(Duration::from_secs(60)),
                        Err(mpsc::RecvTimeoutError::Disconnected)
                    );
                    let snapshot = {
                        let mut jobs = crate::node::lock(&shared);
                        prune(&mut jobs);
                        jobs.clone()
                    };
                    let result = serde_json::to_vec(&snapshot)
                        .map_err(anyhow::Error::from)
                        .and_then(|bytes| crate::secfile::write_private(&path, &bytes));
                    if result.is_err() {
                        tracing::warn!("job history could not be persisted; will retry");
                    }
                    if disconnected {
                        break;
                    }
                }
            })?;
        let history = Self {
            jobs,
            changed: Some(changed),
            writer: Some(writer),
        };
        history.notify();
        Ok(history)
    }

    fn notify(&self) {
        if let Some(changed) = &self.changed {
            let _ = changed.try_send(());
        }
    }
    pub fn push(&mut self, job: JobActivity) {
        let mut jobs = crate::node::lock(&self.jobs);
        jobs.push_front(job);
        prune(&mut jobs);
        drop(jobs);
        self.notify();
    }

    pub fn update(&mut self, id: JobId, update: impl FnOnce(&mut JobActivity)) {
        let mut jobs = crate::node::lock(&self.jobs);
        if let Some(job) = jobs.iter_mut().find(|job| job.job_id == id) {
            update(job);
        }
        prune(&mut jobs);
        drop(jobs);
        self.notify();
    }

    pub fn snapshot(&self) -> Vec<JobActivity> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let mut jobs = crate::node::lock(&self.jobs);
        prune(&mut jobs);
        jobs.iter()
            .cloned()
            .map(|mut job| {
                if matches!(
                    job.state,
                    crate::proto::JobState::Queued | crate::proto::JobState::Running
                ) {
                    job.elapsed_ms = now.saturating_sub(job.started_unix_ms);
                }
                job
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
