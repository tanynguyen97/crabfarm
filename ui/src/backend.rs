//! All blocking farm work lives off the native event/render thread.
use crabfarm::{cargo_cmd, ccache, config, daemon, doctor, farm, node, proto, service};
use zeroize::Zeroizing;

mod appearance;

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
    pub in_farm: bool,
    pub can_invite: bool,
    pub running: bool,
    pub autostart: Result<bool, StartupUnavailable>,
    pub local: Option<proto::Status>,
    pub peers: Vec<(proto::PeerInfo, Option<proto::Status>)>,
    pub counters: Vec<(String, u64)>,
    pub jobs: Option<Vec<proto::JobActivity>>,
    pub settings: config::Config,
    pub cache_path: std::path::PathBuf,
}

impl Snapshot {
    pub fn peer_farm_host(&self, id: proto::NodeId) -> Option<bool> {
        self.counters
            .iter()
            .find(|(key, _)| key == &format!("farm_host.{}", id.to_hex()))
            .map(|(_, v)| *v != 0)
    }
    pub fn supports_machine_tests(&self) -> bool {
        self.local.is_some() && self.counters.iter().any(|(key, _)| key == "farm_host")
    }

    pub fn counter(&self, name: &str) -> u64 {
        self.counters
            .iter()
            .find(|(key, _)| key == name)
            .map_or(0, |(_, value)| *value)
    }
    pub fn peer(
        &self,
        info: &proto::PeerInfo,
        status: Option<&proto::Status>,
    ) -> crate::model::Peer {
        crate::model::Peer {
            online: status.is_some(),
            accepting: status.is_some_and(|s| s.accepting),
            compatible: status.zip(self.local.as_ref()).is_some_and(|(p, l)| {
                p.host_triple == l.host_triple && l.host_triple.contains("windows")
            }),
            failing: node::Reach::from_code(
                self.counter(&format!("reach.{}", info.node_id.to_hex())),
            ) == node::Reach::Failing,
            total: status.map_or(0, |s| s.slots_total),
            busy: status.map_or(0, |s| s.slots_busy),
        }
    }
}

pub enum Request {
    RouteEnable {
        path: std::path::PathBuf,
        enabled: bool,
    },
    RouteInstall(bool),
    Snapshot,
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
    Appearance(crate::model::Appearance),
    AppearanceSaved,
    MachineTest {
        peer: proto::NodeId,
        reverse: bool,
        outcome: proto::MachineTestOutcome,
        elapsed_ms: u64,
    },
    Route(crabfarm::route::Status),
    RouteMessage(String),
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

pub fn execute(request: Request) -> anyhow::Result<Reply> {
    let dir = config::data_dir()?;
    match request {
        Request::RouteEnable { path, enabled } => {
            crabfarm::route::set_enabled(&dir, &path, enabled)?;
            Ok(Reply::Route(crabfarm::route::status(&dir, &path)))
        }
        Request::RouteInstall(enabled) => {
            let message = if enabled {
                let exe = std::env::current_exe()?;
                let cli = exe.with_file_name(if cfg!(windows) {
                    "crabfarm.exe"
                } else {
                    "crabfarm"
                });
                crabfarm::route::install(&dir, &cli)?
            } else {
                crabfarm::route::uninstall(&dir)?
            };
            Ok(Reply::RouteMessage(message))
        }
        Request::LoadAppearance => Ok(Reply::Appearance(appearance::load(&dir))),
        Request::SaveAppearance(value) => {
            appearance::save(&dir, value)?;
            Ok(Reply::AppearanceSaved)
        }
        Request::Snapshot => snapshot(&dir),
        Request::MachineTest { peer, reverse } => {
            let (outcome, elapsed_ms) = crabfarm::machine_tests::run(&dir, peer, reverse);
            Ok(Reply::MachineTest {
                peer,
                reverse,
                outcome,
                elapsed_ms,
            })
        }
        Request::Cache => Ok(Reply::Cache(ccache::disk_usage(&dir))),
        Request::OpenCache => {
            let root = ccache::try_root_dir(&dir)?;
            std::fs::create_dir_all(&root)?;
            crabfarm::shell::open_directory(&root)?;
            Ok(Reply::Message("Opened the local cache folder."))
        }
        Request::ChangeCache { path, mode } => {
            crabfarm::cache_admin::change_location(&dir, &path, mode)?;
            Ok(Reply::Done(
                "Cache folder changed. Start the node when ready. The original folder was retained.",
            ))
        }
        Request::Diagnostics(path) => diagnostics(&dir, path.as_deref()),
        Request::Maintenance(path) => {
            let exe = std::env::current_exe()?;
            let cli = exe.with_file_name(if cfg!(windows) {
                "crabfarm.exe"
            } else {
                "crabfarm"
            });
            Ok(Reply::Maintenance(doctor::maintain(
                &dir,
                path.as_deref(),
                &cli,
            )?))
        }
        Request::ClearCache => clear_cache(&dir),
        Request::Start => start(&dir),
        Request::Stop => stop(&dir),
        Request::Restart => restart(&dir),
        Request::Startup(enabled) => startup(&dir, enabled),
        Request::BuildMode(mode) => {
            crabfarm::settings::set_build_mode(&dir, mode)?;
            apply_settings(&dir)
        }
        Request::ProcMacroPolicy(policy) => {
            crabfarm::settings::set_proc_macro_policy(&dir, policy)?;
            Ok(settings_reply(crabfarm::settings::apply_proc_macro_policy(
                &dir, policy,
            )))
        }
        Request::CacheSettings(settings) => {
            crabfarm::settings::set_cache(&dir, settings)?;
            Ok(settings_reply(crabfarm::settings::apply_cache(
                &dir, settings,
            )))
        }
        Request::Capacity {
            slots,
            local_slots,
            accepting,
        } => {
            crabfarm::settings::set_capacity(&dir, slots, local_slots, accepting)?;
            apply_settings(&dir)
        }
        Request::Setup { name, code } => setup(&dir, name, code),
        Request::JoinFarm { name, code } => join_farm(&dir, name, code),
        Request::Invite(address) => invite(&dir, address),
    }
}

fn apply_settings(dir: &std::path::Path) -> anyhow::Result<Reply> {
    Ok(settings_reply(crabfarm::settings::apply(dir)))
}

fn settings_reply(result: anyhow::Result<crabfarm::settings::ApplyOutcome>) -> Reply {
    match result {
        Ok(crabfarm::settings::ApplyOutcome::Applied) => {
            Reply::Done("Settings applied. Active builds continue.")
        }
        Ok(crabfarm::settings::ApplyOutcome::SavedForNextStart) => {
            Reply::Done("Settings saved for the next node start.")
        }
        Err(_) => Reply::Done(
            "Settings saved, but the node could not apply them. Check that the UI and node are up to date, then retry Apply.",
        ),
    }
}

fn snapshot(dir: &std::path::Path) -> anyhow::Result<Reply> {
    let mut settings = config::Config::load(dir)?;
    let jobs = cargo_cmd::query_activity(dir);
    let (local, peers, counters) = match cargo_cmd::query_status(dir) {
        Some(proto::Message::FarmStatus {
            local,
            peers,
            counters,
        }) => (Some(local), peers, counters),
        _ => (None, vec![], vec![]),
    };
    if let Some(status) = &local {
        settings.slots = status.slots_total;
        settings.accept_remote_jobs = status.accepting;
        if let Some((_, value)) = counters.iter().find(|(key, _)| key == "local_slots") {
            settings.local_slots = *value as u32;
        }
        if let Some((_, value)) = counters.iter().find(|(key, _)| key == "build_mode") {
            settings.build_mode = match value {
                0 => Some(config::BuildMode::Automatic),
                1 => Some(config::BuildMode::PreferRemote),
                2 => Some(config::BuildMode::PreferLocal),
                3 => Some(config::BuildMode::Adaptive),
                _ => settings.build_mode,
            };
        }
    }
    for (key, apply) in [
        (
            "cache_configured",
            (|c: &mut config::Config, value| c.cache = value != 0) as fn(&mut config::Config, u64),
        ),
        ("proc_macro_strict", |c: &mut config::Config, value| {
            c.proc_macro_policy = if value == 1 {
                config::ProcMacroPolicy::Strict
            } else {
                config::ProcMacroPolicy::Sandbox
            };
        }),
        ("cache_worktrees", |c: &mut config::Config, value| {
            c.cache_worktrees = value != 0
        }),
        ("retain_blobs", |c: &mut config::Config, value| {
            c.retain_blobs = value != 0
        }),
        ("cache_max_gb", |c: &mut config::Config, value| {
            c.cache_max_gb = value
        }),
        ("cache_entries_max_gb", |c: &mut config::Config, value| {
            c.cache_entries_max_gb = value
        }),
    ] {
        if let Some((_, value)) = counters.iter().find(|(name, _)| name == key) {
            apply(&mut settings, *value);
        }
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
        in_farm: farm::has_identity(dir),
        can_invite: farm::holds_ca_key(dir),
        running: daemon::node_running(dir),
        autostart,
        local,
        peers,
        counters,
        jobs,
        settings,
        cache_path: ccache::try_root_dir(dir)?,
    })))
}

fn diagnostics(
    dir: &std::path::Path,
    repository: Option<&std::path::Path>,
) -> anyhow::Result<Reply> {
    let facts = doctor::gather_for_project(dir, repository)?;
    Ok(Reply::Diagnostics {
        findings: doctor::diagnose(&facts),
        routing: facts.routing,
    })
}
fn clear_cache(dir: &std::path::Path) -> anyhow::Result<Reply> {
    ccache::clear(dir)?;
    Ok(Reply::Cleared(ccache::disk_usage(dir)))
}
fn start(dir: &std::path::Path) -> anyhow::Result<Reply> {
    anyhow::ensure!(farm::has_identity(dir), "no farm");
    if !daemon::node_running(dir) {
        let target = service::current_target()?;
        service::Host::start_detached(
            &mut service::RealHost::new(dir.to_path_buf()),
            &target.daemon,
        )?;
    }
    Ok(Reply::NodeStarting { restart: false })
}
fn stop(dir: &std::path::Path) -> anyhow::Result<Reply> {
    daemon::stop_node(dir, daemon::STOP_TIMEOUT)?;
    Ok(Reply::Done("Node stopped."))
}
fn restart(dir: &std::path::Path) -> anyhow::Result<Reply> {
    stop(dir)?;
    start(dir)?;
    Ok(Reply::NodeStarting { restart: true })
}
fn startup(dir: &std::path::Path, enabled: bool) -> anyhow::Result<Reply> {
    with_startup_home(
        service::autostart_covers_data_dir(std::env::var_os("CRABFARM_HOME").as_deref()),
        || {
            let target = service::current_target()?;
            let mut host = service::RealHost::new(dir.to_path_buf());
            service::set_autostart(&mut host, &target, enabled)?;
            Ok(Reply::StartupConfigured(enabled))
        },
    )
}

/// Process-only homes represent independent nodes, not the sign-in startup entry.
/// Inject the operation so the guard can be checked without touching the OS.
fn with_startup_home<T>(
    covered: bool,
    operation: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    anyhow::ensure!(covered, "data home differs from sign-in home");
    operation()
}

fn setup(dir: &std::path::Path, name: String, code: Zeroizing<String>) -> anyhow::Result<Reply> {
    anyhow::ensure!(!farm::has_identity(dir), "already in a farm");
    if code.trim().is_empty() {
        crabfarm::farm_admin::create(dir, &name)?;
    } else {
        let code = farm::JoinCode::parse(&code)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(crabfarm::farm_admin::join(dir, &name, &code))?;
    }
    Ok(Reply::Done("Farm configured. Start the node when ready."))
}
fn invite(dir: &std::path::Path, address: String) -> anyhow::Result<Reply> {
    let code = crabfarm::farm_admin::invite(dir, address)?;
    Ok(Reply::Invite(Zeroizing::new(code.encode())))
}

fn join_farm(
    dir: &std::path::Path,
    name: String,
    code: Zeroizing<String>,
) -> anyhow::Result<Reply> {
    // Parse before leaving, so malformed/empty input never changes the old farm.
    let code = farm::JoinCode::parse(code.trim())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(crabfarm::farm_admin::join_another(dir, &name, &code))?;
    Ok(Reply::Done("Joined the farm. Start the node when ready."))
}

#[cfg(test)]
mod tests;
