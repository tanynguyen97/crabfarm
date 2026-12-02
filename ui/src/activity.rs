//! Bounded, in-memory samples of instantaneous node job counts.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub const SAMPLES: usize = 60;
pub const INTERVAL: Duration = Duration::from_secs(3);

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
