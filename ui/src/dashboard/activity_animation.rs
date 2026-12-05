//! Short-lived presentation effects keyed by history identity, never row position.
use super::{Block, Dashboard};
use crate::{backend::Snapshot, model::Tab};
use crabfarm::proto::{JobId, JobState, NodeId};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const ARRIVAL_DURATION: Duration = Duration::from_millis(450);
const SUCCESS_DURATION: Duration = Duration::from_millis(900);

#[derive(Clone, Copy, Default)]
pub(super) struct Effect {
    pub arrival: f32,
    pub success: f32,
}

#[derive(Default)]
struct Transition {
    arrival: Option<Instant>,
    success: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Animations {
    node: Option<NodeId>,
    observed: HashMap<JobId, JobState>,
    transitions: HashMap<JobId, Transition>,
}

impl Dashboard {
    pub(super) fn activity_animation_running(&self) -> bool {
        self.activity_animation_visible()
            && self.activity_animation.is_running()
            && self.blocks.iter().any(|block| {
                matches!(block, Block::JobRow { id: Some(id), .. }
                    if self.activity_animation.transitions.contains_key(id))
            })
    }

    pub(super) fn activity_animation_visible(&self) -> bool {
        self.active && self.state.tab == Tab::Activity && self.state.dialog.is_none()
    }
}

impl Animations {
    pub(super) fn observe(&mut self, snapshot: Option<&Snapshot>, now: Instant, visible: bool) {
        let Some((node, jobs)) = snapshot
            .and_then(|snapshot| Some((snapshot.local.as_ref()?.node_id, snapshot.jobs.as_ref()?)))
        else {
            *self = Self::default();
            return;
        };
        self.expire(now);
        if !visible {
            self.transitions.clear();
        }
        if self.node != Some(node) {
            self.node = Some(node);
            self.observed = jobs.iter().map(|job| (job.job_id, job.state)).collect();
            self.transitions.clear();
            return;
        }
        let current: HashMap<_, _> = jobs.iter().map(|job| (job.job_id, job.state)).collect();
        for job in jobs {
            let previous = self.observed.get(&job.job_id).copied();
            if visible {
                if previous.is_none() {
                    self.transitions.entry(job.job_id).or_default().arrival = Some(now);
                }
                if job.state == JobState::Succeeded && previous != Some(JobState::Succeeded) {
                    self.transitions.entry(job.job_id).or_default().success = Some(now);
                }
            }
        }
        self.observed = current;
        self.transitions
            .retain(|id, _| self.observed.contains_key(id));
    }

    pub(super) fn expire(&mut self, now: Instant) {
        self.transitions.retain(|_, transition| {
            if transition
                .arrival
                .is_some_and(|at| now.saturating_duration_since(at) >= ARRIVAL_DURATION)
            {
                transition.arrival = None;
            }
            if transition
                .success
                .is_some_and(|at| now.saturating_duration_since(at) >= SUCCESS_DURATION)
            {
                transition.success = None;
            }
            transition.arrival.is_some() || transition.success.is_some()
        });
    }

    pub(super) fn is_running(&self) -> bool {
        !self.transitions.is_empty()
    }

    pub(super) fn effect(&self, id: JobId, now: Instant) -> Effect {
        let decay = |at: Option<Instant>, duration: Duration| {
            at.map_or(0., |at| {
                let progress = (now.saturating_duration_since(at).as_secs_f32()
                    / duration.as_secs_f32())
                .min(1.);
                (1. - progress).powi(3)
            })
        };
        self.transitions
            .get(&id)
            .map_or(Effect::default(), |transition| Effect {
                arrival: decay(transition.arrival, ARRIVAL_DURATION),
                success: decay(transition.success, SUCCESS_DURATION),
            })
    }
}

#[cfg(test)]
mod tests;
