//! All blocking farm work lives off the native event/render thread.
use crabfarm::{ccache, config, daemon, doctor, node, proto};
use zeroize::Zeroizing;

mod appearance;
mod cache;
mod diagnostics;
mod lifecycle;
mod membership;
mod observation;
mod routing;
mod settings;
#[cfg(test)]
use lifecycle::with_startup_home;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupUnavailable {
    DataHome,
    Companion,
    Status,
}

impl StartupUnavailable {
    pub fn message(self) -> &'static str {
        match self {
            Self::DataHome => {
                "This data home differs from the one used at sign-in. Open the UI with your sign-in data home to configure startup."
            }
            Self::Companion => {
                "Startup requires crabfarmd beside the UI. Restore the companion daemon, then refresh."
            }
            Self::Status => "Could not read startup settings. Refresh to retry.",
        }
    }
}

pub struct Snapshot {
    pub repositories: Vec<crabfarm::repositories::Repository>,
    pub in_farm: bool,
    pub can_invite: bool,
    pub invite_addresses: Vec<String>,
    pub running: bool,
    pub autostart: Result<bool, StartupUnavailable>,
    pub local: Option<proto::Status>,
    pub peers: Vec<(proto::PeerInfo, Option<proto::Status>)>,
    pub counters: Vec<(String, u64)>,
    pub jobs: Option<std::sync::Arc<Vec<proto::JobActivity>>>,
    pub settings: config::Config,
    pub cache_path: std::path::PathBuf,
}

impl Snapshot {
    pub fn readiness(&self) -> daemon::Readiness {
        daemon::Readiness::from_observation(self.running, self.local.is_some())
    }
    pub fn peer_farm_host(&self, id: proto::NodeId) -> Option<bool> {
        crabfarm::status::farm_host(&self.counters, Some(id))
    }
    pub fn capabilities(&self) -> crabfarm::status::Capabilities {
        crabfarm::status::Capabilities::from_counters(&self.counters)
    }
    pub fn local_slots(&self) -> Option<u32> {
        crabfarm::status::ReportedSettings::local_slots(&self.counters)
    }
    pub fn supports_machine_tests(&self) -> bool {
        self.local.is_some() && self.capabilities().farm_host.is_some()
    }
    pub fn counter(&self, name: &str) -> u64 {
        crabfarm::status::counter_value(&self.counters, name).unwrap_or(0)
    }
    pub fn peer(
        &self,
        info: &proto::PeerInfo,
        status: Option<&proto::Status>,
    ) -> crate::model::Peer {
        let compatible = status
            .zip(self.local.as_ref())
            .is_some_and(|(p, l)| l.compiler_for_host_target_on(p).is_some());
        crate::model::Peer {
            diagnostic_host_supported: compatible,
            online: status.is_some(),
            accepting: status.is_some_and(|s| s.accepting),
            counted_in_capacity_estimate: compatible,
            failing: node::Reach::from_code(
                self.counter(&format!("reach.{}", info.node_id.to_hex())),
            ) == node::Reach::Failing,
            total: status.map_or(0, |s| s.slots_total),
            busy: status.map_or(0, |s| s.slots_busy),
        }
    }
}

pub enum Request {
    RepositoryTest {
        path: std::path::PathBuf,
        demo: bool,
    },
    RouteEnable {
        path: std::path::PathBuf,
        enabled: bool,
    },
    RouteRemote {
        path: std::path::PathBuf,
        peer: String,
    },
    CheckCoordinator {
        path: std::path::PathBuf,
        peer: proto::NodeId,
    },
    RouteStatus(std::path::PathBuf),
    RouteInstall(bool),
    Snapshot,
    ActivitySnapshot,
    TestRemoteBuild(proto::NodeId),
    MachineTest {
        peer: proto::NodeId,
        reverse: bool,
    },
    LoadAppearance,
    SaveAppearance(crate::model::Appearance),
    Cache,
    OpenCache,
    ChangeCache {
        path: std::path::PathBuf,
        mode: crabfarm::cache_admin::ChangeMode,
    },
    Diagnostics(Option<std::path::PathBuf>),
    Maintenance(Option<std::path::PathBuf>),
    ClearCache,
    Start,
    Stop,
    Restart,
    Startup(bool),
    BuildMode(config::BuildMode),
    ProcMacroPolicy(config::ProcMacroPolicy),
    CacheSettings(crabfarm::settings::CacheSettings),
    RemoteBuildSettings(bool),
    Capacity {
        slots: u32,
        local_slots: u32,
        accepting: bool,
    },
    Setup {
        name: String,
        code: Zeroizing<String>,
    },
    JoinFarm {
        name: String,
        code: Zeroizing<String>,
    },
    Invite(String),
}

pub enum Reply {
    RemoteBuildTest(proto::NodeId, Result<(), String>),
    RepositoryTest {
        path: std::path::PathBuf,
        message: &'static str,
    },
    Appearance(crate::model::Appearance),
    AppearanceSaved,
    MachineTest {
        peer: proto::NodeId,
        reverse: bool,
        outcome: proto::MachineTestOutcome,
        elapsed_ms: u64,
    },
    MachineTestUnavailable,
    Route(crabfarm::route::Status),
    RoutingStatus(crabfarm::route::Status),
    CoordinatorChecked {
        peer: proto::NodeId,
        result: crabfarm::remote_build::CoordinatorCheck,
    },
    RouteMessage(String),
    RouteDispatcherBlocked(String),
    Snapshot(Box<Snapshot>),
    Cache(ccache::DiskUsage),
    Cleared(ccache::DiskUsage),
    Diagnostics {
        findings: Vec<doctor::Finding>,
        routing: Option<crabfarm::route::Status>,
    },
    Maintenance(doctor::Maintenance),
    Invite(Zeroizing<String>),
    Message(&'static str),
    Done(&'static str),
    StartupConfigured(bool),
    NodeStarting {
        restart: bool,
    },
}

pub fn handler() -> impl FnMut(Request) -> anyhow::Result<Reply> {
    let mut activity = observation::ActivityCache::default();
    move |request| execute(request, &mut activity)
}

fn execute(request: Request, activity: &mut observation::ActivityCache) -> anyhow::Result<Reply> {
    let dir = config::data_dir()?;
    match request {
        Request::TestRemoteBuild(peer) => Ok(Reply::RemoteBuildTest(
            peer,
            crabfarm::remote_build::test_machine(&dir, peer),
        )),
        Request::RepositoryTest { path, demo } => {
            let message = crabfarm::repositories::test(&dir, &path, &cli_executable()?, demo)?;
            Ok(Reply::RepositoryTest { path, message })
        }
        Request::RouteEnable { path, enabled } => routing::enable(&dir, &path, enabled),
        Request::RouteRemote { path, peer } => {
            crabfarm::repositories::remember(&dir, &path)?;
            crabfarm::route::set_remote(&dir, &path, &peer)?;
            Ok(Reply::Route(crabfarm::route::status(&dir, &path)))
        }
        Request::CheckCoordinator { path, peer } => Ok(Reply::CoordinatorChecked {
            peer,
            result: crabfarm::remote_build::check_coordinator(&dir, &path, peer),
        }),
        Request::RouteStatus(path) => {
            if crabfarm::route::common_dir(&path).is_some() {
                crabfarm::repositories::remember(&dir, &path)?;
            }
            Ok(Reply::RoutingStatus(crabfarm::route::status(&dir, &path)))
        }
        Request::RouteInstall(enabled) => routing::install(&dir, enabled),
        Request::LoadAppearance => Ok(Reply::Appearance(appearance::load(&dir))),
        Request::SaveAppearance(value) => {
            appearance::save(&dir, value)?;
            Ok(Reply::AppearanceSaved)
        }
        Request::Snapshot | Request::ActivitySnapshot => {
            observation::snapshot(&dir, activity, matches!(request, Request::ActivitySnapshot))
        }
        Request::MachineTest { peer, reverse } => observation::machine_test(&dir, peer, reverse),
        Request::Cache => cache::usage(&dir),
        Request::OpenCache => cache::open(&dir),
        Request::ChangeCache { path, mode } => cache::change(&dir, &path, mode),
        Request::Diagnostics(path) => diagnostics::gather(&dir, path.as_deref()),
        Request::Maintenance(path) => diagnostics::maintain(&dir, path.as_deref()),
        Request::ClearCache => cache::clear(&dir),
        Request::Start => lifecycle::start(&dir),
        Request::Stop => lifecycle::stop(&dir),
        Request::Restart => lifecycle::restart(&dir),
        Request::Startup(enabled) => lifecycle::startup(&dir, enabled),
        Request::BuildMode(mode) => settings::build_mode(&dir, mode),
        Request::ProcMacroPolicy(policy) => settings::proc_macro_policy(&dir, policy),
        Request::CacheSettings(settings) => settings::cache(&dir, settings),
        Request::RemoteBuildSettings(settings) => settings::remote_build(&dir, settings),
        Request::Capacity {
            slots,
            local_slots,
            accepting,
        } => settings::capacity(&dir, slots, local_slots, accepting),
        Request::Setup { name, code } => membership::setup(&dir, name, code),
        Request::JoinFarm { name, code } => membership::join_farm(&dir, name, code),
        Request::Invite(address) => membership::invite(&dir, address),
    }
}

fn cli_executable() -> anyhow::Result<std::path::PathBuf> {
    Ok(std::env::current_exe()?.with_file_name(if cfg!(windows) {
        "crabfarm.exe"
    } else {
        "crabfarm"
    }))
}

#[cfg(test)]
mod tests;
