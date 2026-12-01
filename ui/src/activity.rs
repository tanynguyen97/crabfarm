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
mod tests {
    use super::*;

    #[test]
    fn history_preserves_counts_and_gaps_without_fabricating_idle_jobs() {
        let now = Instant::now();
        let counts = Counts {
            local: 2,
            remote: 3,
            serving: 4,
        };
        let mut history = History::default();
        history.record(now, counts);
        history.record(now + INTERVAL * 2, Counts::default());
        let bins = history.bins(now + INTERVAL * 2);
        assert_eq!(bins[57], Some(counts));
        assert_eq!(bins[58], None);
        assert_eq!(bins[59], Some(Counts::default()));
        assert_eq!(counts.total(), 9);
        assert!(
            history
                .bins(now + INTERVAL * 62)
                .iter()
                .all(Option::is_none)
        );
        history.clear();
        assert!(history.bins(now).iter().all(Option::is_none));
    }

    #[test]
    fn history_coalesces_rapid_refreshes_and_stays_bounded() {
        let now = Instant::now();
        let mut history = History::default();
        for i in 0..1000 {
            history.record(
                now + Duration::from_secs(i),
                Counts {
                    local: i,
                    ..Counts::default()
                },
            );
        }
        assert!(history.0.len() <= SAMPLES);
        assert_eq!(
            history.bins(now + Duration::from_secs(999))[59]
                .unwrap()
                .local,
            999
        );
    }
}
