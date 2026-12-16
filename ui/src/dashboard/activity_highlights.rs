//! Static, short-lived row highlights updated only during normal page refreshes.
use crate::backend::Snapshot;
use crabfarm::proto::{JobId, JobState, NodeId};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

const HIGHLIGHT_DURATION: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Highlight {
    #[default]
    None,
    Arrival,
    Success,
}

#[derive(Default)]
pub(super) struct Highlights {
    node: Option<NodeId>,
    observed: HashMap<JobId, JobState>,
    recent: HashMap<JobId, (Highlight, Instant)>,
    sample: Weak<Vec<crabfarm::proto::JobActivity>>,
}

impl Highlights {
    pub(super) fn observe(&mut self, snapshot: Option<&Snapshot>, now: Instant, visible: bool) {
        let Some((node, jobs)) = snapshot
            .and_then(|snapshot| Some((snapshot.local.as_ref()?.node_id, snapshot.jobs.as_ref()?)))
        else {
            *self = Self::default();
            return;
        };
        self.recent.retain(|_, (_, at)| {
            visible && now.saturating_duration_since(*at) < HIGHLIGHT_DURATION
        });
        let sample = Arc::downgrade(jobs);
        if self.node == Some(node) && self.sample.ptr_eq(&sample) {
            return;
        }
        self.sample = sample;
        if self.node != Some(node) {
            self.node = Some(node);
            self.observed = jobs.iter().map(|job| (job.job_id, job.state)).collect();
            self.recent.clear();
            return;
        }
        let current: HashMap<_, _> = jobs.iter().map(|job| (job.job_id, job.state)).collect();
        for job in jobs.iter() {
            let previous = self.observed.get(&job.job_id).copied();
            if visible {
                // Success supersedes arrival and gets its own full highlight period.
                let highlight =
                    if job.state == JobState::Succeeded && previous != Some(JobState::Succeeded) {
                        Highlight::Success
                    } else if previous.is_none() {
                        Highlight::Arrival
                    } else {
                        continue;
                    };
                self.recent.insert(job.job_id, (highlight, now));
            }
        }
        self.observed = current;
        self.recent.retain(|id, _| self.observed.contains_key(id));
    }

    pub(super) fn highlight(&self, id: JobId) -> Highlight {
        self.recent
            .get(&id)
            .map_or(Highlight::None, |(highlight, _)| *highlight)
    }
}

#[cfg(test)]
mod tests;
