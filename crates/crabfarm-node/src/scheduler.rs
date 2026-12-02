//! Job placement (DESIGN section 4). Pure functions: the node feeds them the
//! peer statuses and acts on the answer.
//!
//! P1 simplification: `speed` is the constant [`REFERENCE_SPEED`] for every
//! node, so a candidate's score is its free slots times 100 minus the link
//! penalty. One second of upload costs as much as one free slot.

use crate::config::BuildMode;
use crate::proto::{Status, ToolchainId};

/// Relative per-slot throughput of every node in P1 (no benchmark yet).
pub const REFERENCE_SPEED: u32 = 100;
/// Bandwidth assumed until a transfer to the peer was measured (100 Mbit/s).
pub const DEFAULT_BANDWIDTH_BPS: u64 = 100_000_000;

/// What a job needs from the executing peer.
pub struct JobNeeds<'a> {
    pub toolchain: &'a ToolchainId,
    pub target: &'a str,
    /// Proc-macro jobs: the peer must run the same host triple (until P3).
    pub needs_host: bool,
    pub local_host: &'a str,
}

/// Can this peer take the job right now? (Free slots are checked separately.)
pub fn eligible(status: &Status, needs: &JobNeeds) -> bool {
    if !status.accepting {
        return false;
    }
    if needs.needs_host && status.host_triple != needs.local_host {
        return false;
    }
    status
        .toolchains
        .iter()
        .zip(&status.targets)
        .any(|(t, targets)| {
            t.same_compiler(needs.toolchain) && targets.iter().any(|x| x == needs.target)
        })
}

/// Score points lost for uploading `upload_bytes`: one reference slot per second.
pub fn link_penalty(upload_bytes: u64, bandwidth_bps: u64) -> i64 {
    let bw = bandwidth_bps.max(1) as u128;
    let millis = (upload_bytes as u128 * 8 * 1000) / bw;
    (millis as i64).saturating_mul(REFERENCE_SPEED as i64) / 1000
}

pub fn score(free_slots: u32, speed: u32, penalty: i64) -> i64 {
    free_slots as i64 * speed as i64 - penalty
}

/// A peer that passed `eligible`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub free_slots: u32,
    pub speed: u32,
    pub upload_bytes: u64,
    pub bandwidth_bps: u64,
}

impl Candidate {
    pub fn score(&self) -> i64 {
        score(
            self.free_slots,
            self.speed,
            link_penalty(self.upload_bytes, self.bandwidth_bps),
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    Local,
    /// Index into the candidate list.
    Peer(usize),
}

/// Pick where a job runs. Local is a candidate with link cost 0 while it has a
/// free slot; peers without a free slot are never chosen; ties go local.
/// PreferRemote picks the best peer with a free slot whenever one exists.
/// PreferLocal uses free local capacity first, then spills to the best peer.
pub fn choose(local_free: u32, mode: impl Into<BuildMode>, cands: &[Candidate]) -> Choice {
    let mode = mode.into();
    if mode == BuildMode::PreferLocal && local_free > 0 {
        return Choice::Local;
    }
    let best_peer = cands
        .iter()
        .enumerate()
        .filter(|(_, c)| c.free_slots > 0)
        .max_by_key(|(i, c)| (c.score(), std::cmp::Reverse(*i)))
        .map(|(i, c)| (i, c.score()));
    match best_peer {
        None => Choice::Local,
        Some((i, _)) if matches!(mode, BuildMode::PreferRemote | BuildMode::Adaptive) => {
            Choice::Peer(i)
        }
        Some((i, s)) => {
            if local_free > 0 && score(local_free, REFERENCE_SPEED, 0) >= s {
                Choice::Local
            } else {
                Choice::Peer(i)
            }
        }
    }
}

#[cfg(test)]
mod tests;
