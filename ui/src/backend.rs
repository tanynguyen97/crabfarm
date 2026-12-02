//! All blocking farm work lives off the native event/render thread.
use crabfarm::{cargo_cmd, ccache, config, daemon, doctor, farm, node, proto, service};
use zeroize::Zeroizing;

pub struct Snapshot {
    pub in_farm: bool,
    pub can_invite: bool,
    pub running: bool,
    pub autostart: Option<bool>,
    pub local: Option<proto::Status>,
    pub peers: Vec<(proto::PeerInfo, Option<proto::Status>)>,
    pub counters: Vec<(String, u64)>,
    pub jobs: Option<Vec<proto::JobActivity>>,
    pub settings: config::Config,
}

impl Snapshot {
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
    RouteCheck(std::path::PathBuf),
    RouteEnable {
        path: std::path::PathBuf,
        enabled: bool,
    },
    RouteInstall(bool),
    Snapshot,
    Cache,
    Diagnostics,
    ClearCache,
    Start,
    Stop,
    Startup(bool),
    BuildMode(config::BuildMode),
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
    Route(crabfarm::route::Status),
    RouteMessage(String),
    Snapshot(Box<Snapshot>),
    Cache(ccache::DiskUsage),
    Diagnostics(Vec<doctor::Finding>),
    Invite(Zeroizing<String>),
    Done(&'static str),
}

pub fn execute(request: Request) -> anyhow::Result<Reply> {
    let dir = config::data_dir()?;
    match request {
        Request::RouteCheck(path) => Ok(Reply::Route(crabfarm::route::status(&dir, &path))),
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
        Request::Snapshot => snapshot(&dir),
        Request::Cache => Ok(Reply::Cache(ccache::disk_usage(&dir))),
        Request::Diagnostics => diagnostics(&dir),
        Request::ClearCache => clear_cache(&dir),
        Request::Start => start(&dir),
        Request::Stop => stop(&dir),
        Request::Startup(enabled) => startup(&dir, enabled),
        Request::BuildMode(mode) => {
            crabfarm::settings::set_build_mode(&dir, mode)?;
            Ok(Reply::Done(
                "Build scheduling saved. Restart the node to apply the change.",
            ))
        }
        Request::Setup { name, code } => setup(&dir, name, code),
        Request::JoinFarm { name, code } => join_farm(&dir, name, code),
        Request::Invite(address) => invite(&dir, address),
    }
}

fn snapshot(dir: &std::path::Path) -> anyhow::Result<Reply> {
    let settings = config::Config::load(dir)?;
    let jobs = cargo_cmd::query_activity(dir);
    let (local, peers, counters) = match cargo_cmd::query_status(dir) {
        Some(proto::Message::FarmStatus {
            local,
            peers,
            counters,
        }) => (Some(local), peers, counters),
        _ => (None, vec![], vec![]),
    };
    let autostart = with_startup_home(std::env::var_os("CRABFARM_HOME").as_deref(), || {
        let target = service::current_target()?;
        Ok(service::status(&service::RealHost::new(dir.to_path_buf()), &target)?.autostart)
    })
    .ok();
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
    })))
}

fn diagnostics(dir: &std::path::Path) -> anyhow::Result<Reply> {
    Ok(Reply::Diagnostics(doctor::diagnose(&doctor::gather(dir)?)))
}
fn clear_cache(dir: &std::path::Path) -> anyhow::Result<Reply> {
    ccache::clear(dir)?;
    Ok(Reply::Done("Local compile cache cleared."))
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
    Ok(Reply::Done("Node start requested."))
}
fn stop(dir: &std::path::Path) -> anyhow::Result<Reply> {
    daemon::stop_node(dir, daemon::STOP_TIMEOUT)?;
    Ok(Reply::Done("Node stopped."))
}
fn startup(dir: &std::path::Path, enabled: bool) -> anyhow::Result<Reply> {
    with_startup_home(std::env::var_os("CRABFARM_HOME").as_deref(), || {
        let target = service::current_target()?;
        let mut host = service::RealHost::new(dir.to_path_buf());
        if enabled {
            service::install(&mut host, &target)?;
        } else {
            service::uninstall(&mut host, &target)?;
        }
        Ok(Reply::Done("Startup configuration updated."))
    })
}

/// Custom homes represent independent nodes, not the default startup entry.
/// Inject the operation so the guard can be checked without touching the OS.
fn with_startup_home<T>(
    home: Option<&std::ffi::OsStr>,
    operation: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    anyhow::ensure!(service::autostart_covers_data_dir(home), "custom home");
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
mod tests {
    use super::*;
    use crabfarm::proto::{NodeId, Status};

    #[test]
    fn custom_home_never_reads_or_changes_default_startup() {
        let mut called = false;
        let result = with_startup_home(Some(std::ffi::OsStr::new("fixture-home")), || {
            called = true;
            Ok(true)
        });
        assert!(
            !called,
            "custom home accessed default startup configuration"
        );
        assert!(result.is_err());
    }

    #[test]
    fn default_home_allows_startup_and_propagates_results() {
        for home in [None, Some(std::ffi::OsStr::new(""))] {
            assert!(with_startup_home(home, || Ok(true)).unwrap());
            assert!(
                with_startup_home(home, || Err::<(), _>(anyhow::anyhow!("fixture failure")))
                    .is_err()
            );
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            in_farm: true,
            can_invite: true,
            running: true,
            autostart: None,
            local: Some(Status {
                node_id: NodeId([1; 16]),
                node_name: "local".into(),
                host_triple: "x86_64-pc-windows-msvc".into(),
                slots_total: 4,
                slots_busy: 1,
                queue_len: 0,
                speed: 100,
                toolchains: vec![],
                targets: vec![],
                accepting: true,
            }),
            peers: vec![],
            counters: vec![("jobs.completed".into(), 7)],
            jobs: Some(vec![]),
            settings: Default::default(),
        }
    }

    #[test]
    fn counter_returns_value_and_zero_for_unknown_name() {
        let snapshot = snapshot();
        assert_eq!(snapshot.counter("jobs.completed"), 7);
        assert_eq!(snapshot.counter("jobs.failed"), 0);
    }

    #[test]
    fn peer_maps_status_and_reachability_counter() {
        let mut snapshot = snapshot();
        let peer_id = NodeId([2; 16]);
        let info = proto::PeerInfo {
            node_id: peer_id,
            node_name: "peer".into(),
            addrs: vec![],
            last_seen: 0,
        };
        snapshot
            .counters
            .push((format!("reach.{}", peer_id.to_hex()), 3));
        let status = Status {
            node_id: peer_id,
            node_name: "peer".into(),
            host_triple: "x86_64-pc-windows-msvc".into(),
            slots_total: 8,
            slots_busy: 2,
            queue_len: 1,
            speed: 90,
            toolchains: vec![],
            targets: vec![],
            accepting: false,
        };

        let peer = snapshot.peer(&info, Some(&status));
        assert!(peer.online);
        assert!(!peer.accepting);
        assert!(peer.compatible);
        assert!(peer.failing);
        assert_eq!((peer.total, peer.busy), (8, 2));
    }
}
