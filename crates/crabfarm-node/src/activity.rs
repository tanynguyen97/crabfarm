//! Bounded metadata-only history of jobs submitted to this node.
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
mod tests {
    use super::*;
    use crate::proto::JobState;

    #[test]
    fn history_survives_restart_and_marks_unfinished_jobs_disconnected() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut history = History::open(dir.path()).unwrap();
            history.push(JobActivity {
                job_id: JobId([9; 16]),
                crate_name: "persisted".into(),
                started_unix_ms: now_ms(),
                elapsed_ms: 12,
                destination: Some(crate::proto::JobDestination::Local),
                state: JobState::Running,
                local_reason: None,
            });
        }
        let history = History::open(dir.path()).unwrap();
        let jobs = history.snapshot();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].crate_name, "persisted");
        assert_eq!(jobs[0].state, JobState::Disconnected);
    }

    #[test]
    fn history_expires_jobs_after_seven_days() {
        let mut history = History::default();
        history.push(JobActivity {
            job_id: JobId([1; 16]),
            crate_name: "expired".into(),
            started_unix_ms: now_ms() - 7 * 24 * 60 * 60 * 1000 - 1,
            elapsed_ms: 1,
            destination: None,
            state: JobState::Succeeded,
            local_reason: None,
        });
        assert!(history.snapshot().is_empty());
    }

    #[test]
    fn corrupt_history_is_reported_without_overwriting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("activity.json");
        std::fs::write(&path, b"not json").unwrap();
        assert!(History::open(dir.path()).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"not json");
    }

    #[test]
    fn successful_job_and_updated_result_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut history = History::open(dir.path()).unwrap();
            history.push(JobActivity {
                job_id: JobId([2; 16]),
                crate_name: "completed".into(),
                started_unix_ms: now_ms(),
                elapsed_ms: 0,
                destination: None,
                state: JobState::Queued,
                local_reason: None,
            });
            history.update(JobId([2; 16]), |job| {
                job.state = JobState::Succeeded;
                job.elapsed_ms = 125;
            });
        }
        let history = History::open(dir.path()).unwrap();
        let jobs = history.snapshot();
        assert_eq!(jobs[0].state, JobState::Succeeded);
        assert_eq!(jobs[0].elapsed_ms, 125);
    }

    #[test]
    fn recent_jobs_are_bounded_newest_first_and_updated_in_place() {
        let mut history = History::default();
        for n in 0..=HISTORY_LIMIT {
            history.push(JobActivity {
                job_id: JobId((n as u128).to_le_bytes()),
                crate_name: format!("crate_{n}"),
                started_unix_ms: now_ms() + n as u64,
                elapsed_ms: 0,
                destination: None,
                state: JobState::Queued,
                local_reason: None,
            });
        }
        let id = JobId((HISTORY_LIMIT as u128).to_le_bytes());
        history.update(id, |job| {
            job.state = JobState::Succeeded;
            job.elapsed_ms = 42;
        });
        let jobs = history.snapshot();
        assert_eq!(jobs.len(), HISTORY_LIMIT);
        assert_eq!(jobs[0].job_id, id);
        assert_eq!(jobs[0].state, JobState::Succeeded);
        assert_eq!(jobs[0].elapsed_ms, 42);
        assert_eq!(jobs.last().unwrap().crate_name, "crate_1");
    }
}
