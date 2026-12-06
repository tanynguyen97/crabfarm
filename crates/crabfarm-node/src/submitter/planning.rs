//! Peer selection and pending-reservation accounting.

use super::preparation::{PrepError, Prepared, env_path};
use super::{SubmitInfo, under_prefix};
use crate::node::{Node, PeerView, PendingGuard, lock};
use crate::proto::{BlobHash, JobSpec, LocalReason, NodeId};
use crate::scheduler::{self, Candidate, Choice, JobNeeds};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

pub(super) struct Plan {
    pub(super) spec: JobSpec,
    /// Peers to try, best first (at most two are tried).
    pub(super) targets: Vec<NodeId>,
    /// Local file for every blob the peer may ask for.
    pub(super) files: HashMap<BlobHash, PathBuf>,
    /// Released once the peer confirmed the reservation (its own status then counts the slot).
    pub(super) pending: std::sync::Mutex<Option<PendingGuard>>,
}

impl Node {
    /// Eligible peers with a free slot, and whether any peer was eligible at all.
    pub(super) fn peer_views(&self, spec: &JobSpec) -> (Vec<PeerView>, bool) {
        let needs = JobNeeds {
            toolchain: &spec.toolchain,
            target: &spec.target,
            needs_host: spec.needs_host || !spec.cache_paths.is_empty(),
            local_host: &self.host_triple,
        };
        self.peer_registry().placement(&needs, Instant::now())
    }

    /// Count and log an `UnknownDependency` fallback (CF-35, CF-44, CF-45).
    /// Each distinct unknown dependency file is logged once at INFO (capped) so
    /// the cause is visible in `node.log` without flooding it.
    pub(super) fn note_unknown_dep(&self, crate_name: &str, u: crate::depgraph::Unknown) {
        tracing::debug!(crate_name, "{u}");
        let (counter, kind, path) = match &u {
            crate::depgraph::Unknown::NotRecorded(p) => {
                ("unknown_dep.not_recorded", "not built through crabfarm", p)
            }
            crate::depgraph::Unknown::Changed(p) => {
                ("unknown_dep.changed", "changed since it was recorded", p)
            }
        };
        self.count(counter, 1);
        let first_seen = {
            let mut logged = lock(&self.logged_unknown_deps);
            logged.len() < 64 && logged.insert(path.clone())
        };
        if first_seen {
            let file = path.path.rsplit(['\\', '/']).next().unwrap_or(&path.path);
            tracing::info!(
                crate_name,
                dep = file,
                "running locally: dependency was {kind}"
            );
        }
    }

    pub(super) async fn plan(
        self: &Arc<Self>,
        spec: JobSpec,
        info: &SubmitInfo,
        prepared: Option<Result<Prepared, PrepError>>,
        policy: crate::config::ProcMacroPolicy,
    ) -> Result<Plan, LocalReason> {
        // DESIGN section 10: configured prefixes never leave the machine.
        let manifest = env_path(&spec, "CARGO_MANIFEST_DIR");
        let mut roots = vec![&info.input];
        roots.extend(manifest.as_ref());
        if roots.iter().any(|p| under_prefix(&self.cfg.local_only, p)) {
            return Err(LocalReason::LocalOnlyPath);
        }
        let sensitive = roots.iter().any(|p| under_prefix(&self.cfg.sensitive, p));

        let local_free = self.local_sem.available_permits();
        let (views, any) = self.peer_views(&spec);
        if views.is_empty() {
            return Err(if any {
                LocalReason::PeersBusy
            } else {
                LocalReason::NoPeer
            });
        }
        let cands: Vec<Candidate> = views
            .iter()
            .map(|v| Candidate {
                free_slots: v.free,
                speed: v.speed,
                upload_bytes: 0,
                bandwidth_bps: v.bandwidth,
            })
            .collect();
        if scheduler::choose(local_free, self.settings().build_mode, &cands) == Choice::Local {
            return Err(LocalReason::LocalSlotFree);
        }

        // Inputs cost disk and CPU; only now that a peer looks better (unless
        // the compile cache collected them already).
        let crate_name = spec.crate_name.clone();
        let prep = match prepared {
            Some(r) => r,
            None => self.prepare(spec, info, sensitive, policy).await,
        };
        let Prepared { spec, files, .. } = match prep {
            Ok(p) => p,
            Err(PrepError::Local(reason)) => return Err(reason),
            Err(PrepError::StrictProcMacro) => return Err(self.note_strict_proc_macro(&crate_name)),
            Err(PrepError::UnknownDep(u)) => {
                self.note_unknown_dep(&crate_name, u);
                return Err(LocalReason::UnknownDependency);
            }
        };

        // Second round: the proc-macro closure may have narrowed the peers, and
        // the upload is known now.
        let (views, any) = self.peer_views(&spec);
        if views.is_empty() {
            return Err(if any {
                LocalReason::PeersBusy
            } else {
                LocalReason::NoPeer
            });
        }
        let cands: Vec<Candidate> = {
            let peers = lock(&self.peers);
            views
                .iter()
                .map(|v| {
                    let sent = peers.get(&v.id).map(|p| &p.sent);
                    let upload: u64 = spec
                        .inputs
                        .iter()
                        .filter(|i| !sent.is_some_and(|s| s.contains(&i.hash)))
                        .map(|i| i.size)
                        .sum();
                    Candidate {
                        free_slots: v.free,
                        speed: v.speed,
                        upload_bytes: upload,
                        bandwidth_bps: v.bandwidth,
                    }
                })
                .collect()
        };
        let first = match scheduler::choose(local_free, self.settings().build_mode, &cands) {
            Choice::Local => return Err(LocalReason::LocalSlotFree),
            Choice::Peer(i) => i,
        };
        let mut order: Vec<usize> = (0..views.len()).filter(|i| *i != first).collect();
        order.sort_by_key(|i| std::cmp::Reverse(cands[*i].score()));
        let targets: Vec<NodeId> = std::iter::once(first)
            .chain(order)
            .map(|i| views[i].id)
            .collect();

        let pending = self.peer_registry().reserve(targets[0]);
        Ok(Plan {
            spec,
            targets,
            files,
            pending: std::sync::Mutex::new(pending),
        })
    }
}

#[cfg(test)]
mod tests;
