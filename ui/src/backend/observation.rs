use super::{Reply, Snapshot, StartupUnavailable};
use crabfarm::{ccache, config, farm, proto, service};
use std::sync::Arc;

type Jobs = Arc<Vec<proto::JobActivity>>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Revision {
    node: proto::NodeId,
    instance: u64,
    history: u64,
}

impl Revision {
    fn from_status(status: &crabfarm::status::StatusReply) -> Option<Self> {
        Some(Self {
            node: status.local.node_id,
            instance: status.instance()?,
            history: status.counter(crabfarm::status::ACTIVITY_REVISION)?,
        })
    }
}

#[derive(Default)]
pub(super) struct ActivityCache {
    sample: Option<(Revision, Jobs)>,
}

impl ActivityCache {
    fn reuse(&self, status: &crabfarm::status::StatusReply) -> Option<Jobs> {
        let (revision, jobs) = self.sample.as_ref()?;
        (Revision::from_status(status) == Some(*revision)).then(|| Arc::clone(jobs))
    }
}

pub(super) fn snapshot(
    dir: &std::path::Path,
    activity: &mut ActivityCache,
    include_activity: bool,
) -> anyhow::Result<Reply> {
    let saved = config::Config::load(dir)?;
    let mut reused = None;
    let crabfarm::status::Observation {
        lock_held,
        status,
        jobs,
    } = crabfarm::status::observe_with_activity(dir, |status| {
        if !include_activity {
            return false;
        }
        reused = activity.reuse(status);
        reused.is_none()
    });
    let jobs = reused.or_else(|| jobs.map(Arc::new));
    // Tag with the revision from before the history query. A concurrent edit
    // may cause one extra fetch, but can never mark stale jobs as a newer revision.
    activity.sample = status
        .as_ref()
        .and_then(Revision::from_status)
        .zip(jobs.clone());
    let mut settings = status
        .as_ref()
        .map(|status| status.effective_settings(&saved))
        .unwrap_or_else(|| saved.clone());
    // The coordinator editor edits saved values; its active values come from the counters.
    settings.remote_build = saved.remote_build;
    let (local, mut peers, counters) = status
        .map(|s| (Some(s.local), s.peers, s.counters))
        .unwrap_or_default();
    if local.is_none()
        && farm::has_identity(dir)
        && let Ok(book) = crabfarm::discovery::PeerBook::load(dir)
    {
        peers = book.peers.into_iter().map(|peer| (peer, None)).collect();
    }
    let autostart =
        if service::autostart_covers_data_dir(std::env::var_os("CRABFARM_HOME").as_deref()) {
            service::current_target()
                .map_err(|_| StartupUnavailable::Companion)
                .and_then(|target| {
                    service::status(&service::RealHost::new(dir.to_path_buf()), &target)
                        .map(|status| status.autostart)
                        .map_err(|_| StartupUnavailable::Status)
                })
        } else {
            Err(StartupUnavailable::DataHome)
        };
    Ok(Reply::Snapshot(Box::new(Snapshot {
        repositories: crabfarm::repositories::list(dir)?,
        in_farm: farm::has_identity(dir),
        can_invite: farm::holds_ca_key(dir),
        invite_addresses: crabfarm::farm_admin::invite_addresses(dir, &settings.listen, lock_held),
        running: lock_held,
        autostart,
        local,
        peers,
        counters,
        jobs,
        settings,
        cache_path: ccache::try_root_dir(dir)?,
    })))
}

#[cfg(test)]
mod tests;

pub(super) fn machine_test(
    dir: &std::path::Path,
    peer: proto::NodeId,
    reverse: bool,
) -> anyhow::Result<Reply> {
    let started = std::time::Instant::now();
    let (outcome, elapsed_ms) = match crabfarm::machine_tests::observe(dir, peer, reverse) {
        Ok(result) => result,
        Err(crabfarm::machine_tests::ObservationError::TimedOut) => (
            proto::MachineTestOutcome::TimedOut,
            started.elapsed().as_millis() as u64,
        ),
        Err(crabfarm::machine_tests::ObservationError::Unavailable) => {
            return Ok(Reply::MachineTestUnavailable);
        }
    };
    Ok(Reply::MachineTest {
        peer,
        reverse,
        outcome,
        elapsed_ms,
    })
}
