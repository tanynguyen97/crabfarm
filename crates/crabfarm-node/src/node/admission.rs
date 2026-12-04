//! Bounded connection admission and flood-log suppression.

use super::lock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// Rate-limits noisy flood-reachable log lines (CF-45 / review MINOR 2).
pub(super) struct RateLimitedLog {
    interval: Duration,
    state: Mutex<(Option<Instant>, u64)>,
}

impl RateLimitedLog {
    pub(super) fn new(interval: Duration) -> Self {
        Self {
            interval,
            state: Mutex::new((None, 0)),
        }
    }

    /// Returns `Some(suppressed_since_last)` when a log line should be emitted.
    pub(super) fn allow(&self) -> Option<u64> {
        let now = Instant::now();
        let mut s = lock(&self.state);
        match s.0 {
            None => {
                s.0 = Some(now);
                let sup = std::mem::take(&mut s.1);
                Some(sup)
            }
            Some(last) if now.duration_since(last) >= self.interval => {
                s.0 = Some(now);
                let sup = std::mem::take(&mut s.1);
                Some(sup)
            }
            Some(_) => {
                s.1 = s.1.saturating_add(1);
                None
            }
        }
    }
}

/// Caps on inbound connections, so a flood of connects (or of slow handshakes)
/// cannot exhaust tasks and memory. Excess connections are dropped at accept.
pub struct InboundLimits {
    all: Arc<Semaphore>,
    unauthenticated: Arc<Semaphore>,
}

/// Held for the life of an inbound connection; `unauthenticated` is dropped as
/// soon as the peer proved it is a farm member.
pub struct InboundPermit {
    _all: tokio::sync::OwnedSemaphorePermit,
    pub unauthenticated: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl InboundLimits {
    pub fn new(max_all: usize, max_unauthenticated: usize) -> InboundLimits {
        InboundLimits {
            all: Arc::new(Semaphore::new(max_all)),
            unauthenticated: Arc::new(Semaphore::new(max_unauthenticated)),
        }
    }

    pub fn admit(&self) -> Option<InboundPermit> {
        let all = self.all.clone().try_acquire_owned().ok()?;
        let unauth = self.unauthenticated.clone().try_acquire_owned().ok()?;
        Some(InboundPermit {
            _all: all,
            unauthenticated: Some(unauth),
        })
    }
}
