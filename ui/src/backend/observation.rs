use super::{Reply, Snapshot, StartupUnavailable};
use crabfarm::{ccache, config, farm, proto, service};

pub(super) fn snapshot(dir: &std::path::Path) -> anyhow::Result<Reply> {
    let saved = config::Config::load(dir)?;
    let crabfarm::status::Observation {
        lock_held,
        status,
        jobs,
    } = crabfarm::status::observe(dir);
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
