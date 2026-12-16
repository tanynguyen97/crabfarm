//! Bounded, in-memory history of node job counts.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub const SAMPLES: usize = 60;
pub const INTERVAL: Duration = Duration::from_secs(3);

use crabfarm::proto::{JobActivity, JobDestination, JobState};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum DestinationFilter {
    #[default]
    All,
    Local,
    Remote,
    Serving,
    Cache,
    Pending,
}

impl std::fmt::Display for DestinationFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

impl DestinationFilter {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Local,
        Self::Remote,
        Self::Serving,
        Self::Cache,
        Self::Pending,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All destinations",
            Self::Local => "Local",
            Self::Remote => "Remote",
            Self::Serving => "Serving",
            Self::Cache => "Cache",
            Self::Pending => "Pending",
        }
    }

    fn matches(self, destination: Option<JobDestination>) -> bool {
        matches!(
            (self, destination),
            (Self::All, _)
                | (Self::Local, Some(JobDestination::Local))
                | (Self::Remote, Some(JobDestination::Remote(_)))
                | (Self::Serving, Some(JobDestination::Serving(_)))
                | (Self::Cache, Some(JobDestination::Cache))
                | (Self::Pending, None)
        )
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum StatusFilter {
    #[default]
    All,
    Active,
    Succeeded,
    Failed,
    Disconnected,
}

impl std::fmt::Display for StatusFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

impl StatusFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Active,
        Self::Succeeded,
        Self::Failed,
        Self::Disconnected,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All statuses",
            Self::Active => "Active",
            Self::Succeeded => "Succeeded",
            Self::Failed => "Failed",
            Self::Disconnected => "Disconnected",
        }
    }

    fn matches(self, state: JobState) -> bool {
        matches!(
            (self, state),
            (Self::All, _)
                | (Self::Active, JobState::Queued | JobState::Running)
                | (Self::Succeeded, JobState::Succeeded)
                | (Self::Failed, JobState::Failed)
                | (Self::Disconnected, JobState::Disconnected)
        )
    }
}

/// Presentation-only filtering of the full retained history, before pagination.
#[derive(Default)]
pub struct JobFilters {
    pub destination: DestinationFilter,
    pub status: StatusFilter,
}

impl JobFilters {
    pub fn apply<'a>(&self, jobs: &'a [JobActivity], query: &str) -> Vec<&'a JobActivity> {
        let query = query.trim().to_lowercase();
        jobs.iter()
            .filter(|job| {
                (query.is_empty()
                    || job.crate_name.to_lowercase().contains(&query)
                    || job
                        .repo_name
                        .as_deref()
                        .is_some_and(|repo| repo.to_lowercase().contains(&query)))
                    && self.destination.matches(job.destination)
                    && self.status.matches(job.state)
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub local: u64,
    pub remote: u64,
    pub serving: u64,
}

impl Counts {
    pub fn total(self) -> u64 {
        self.local
            .saturating_add(self.remote)
            .saturating_add(self.serving)
    }
}

#[derive(Default)]
pub struct History(VecDeque<(Instant, Counts)>);

impl History {
    pub fn record(&mut self, now: Instant, counts: Counts) {
        if self
            .0
            .back()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) < INTERVAL)
        {
            self.0.pop_back();
        }
        self.0.push_back((now, counts));
        while self.0.len() > SAMPLES {
            self.0.pop_front();
        }
    }

    /// Replace the chart with the node's newest-first interval peaks. Missing or
    /// malformed bucket fields remain gaps rather than fabricating idle time.
    pub fn replace_peaks(&mut self, now: Instant, counters: &[(String, u64)]) -> bool {
        let Some(count) = crabfarm::status::counter_value(counters, "running_history.count") else {
            return false;
        };
        self.clear();
        let count = usize::try_from(count)
            .ok()
            .filter(|count| *count <= SAMPLES)
            .unwrap_or(0);
        for age in (0..count).rev() {
            let get = |series| {
                crabfarm::status::counter_value(
                    counters,
                    &format!("running_history.{age}.{series}"),
                )
            };
            if let (Some(local), Some(remote), Some(serving), Some(at)) = (
                get("local"),
                get("remote"),
                get("serving"),
                now.checked_sub(INTERVAL * age as u32),
            ) {
                self.0.push_back((
                    at,
                    Counts {
                        local,
                        remote,
                        serving,
                    },
                ));
            }
        }
        true
    }

    pub fn bins(&self, now: Instant) -> [Option<Counts>; SAMPLES] {
        let mut bins = [None; SAMPLES];
        for &(at, counts) in &self.0 {
            let age = now.saturating_duration_since(at).as_secs() / INTERVAL.as_secs();
            if age < SAMPLES as u64 {
                bins[SAMPLES - 1 - age as usize] = Some(counts);
            }
        }
        bins
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests;
