//! All blocking farm work lives off the native event/render thread.
use crabfarm::{cargo_cmd, ccache, config, daemon, discovery, doctor, farm, node, proto, service};
use std::time::Duration;
use zeroize::Zeroizing;

pub struct Snapshot {
    pub in_farm: bool,
    pub can_invite: bool,
    pub running: bool,
    pub autostart: Option<bool>,
    pub local: Option<proto::Status>,
    pub peers: Vec<(proto::PeerInfo, Option<proto::Status>)>,
    pub counters: Vec<(String, u64)>,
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
            failing: self.counter(&format!("reach.{}", info.node_id.to_hex())) == 3,
            total: status.map_or(0, |s| s.slots_total),
            busy: status.map_or(0, |s| s.slots_busy),
        }
    }
}

pub enum Request {
    Snapshot,
    Cache,
    Diagnostics,
    ClearCache,
    Start,
    Stop,
    Startup(bool),
    Setup {
        name: String,
        code: Zeroizing<String>,
    },
    Invite(String),
}

pub enum Reply {
    Snapshot(Box<Snapshot>),
    Cache(ccache::DiskUsage),
    Diagnostics(Vec<doctor::Finding>),
    Invite(Zeroizing<String>),
    Done(&'static str),
}

pub fn execute(request: Request) -> anyhow::Result<Reply> {
    let dir = config::data_dir()?;
    match request {
        Request::Snapshot => {
            let settings = config::Config::load(&dir)?;
            let running = daemon::node_running(&dir);
            let (local, peers, counters) = match cargo_cmd::query_status(&dir) {
                Some(proto::Message::FarmStatus {
                    local,
                    peers,
                    counters,
                }) => (Some(local), peers, counters),
                _ => (None, vec![], vec![]),
            };
            let autostart =
                if service::autostart_covers_data_dir(std::env::var_os("CRABFARM_HOME").as_deref())
                {
                    service::current_target().ok().and_then(|target| {
                        service::status(&service::RealHost::new(dir.clone()), &target)
                            .ok()
                            .map(|s| s.autostart)
                    })
                } else {
                    None
                };
            Ok(Reply::Snapshot(Box::new(Snapshot {
                in_farm: farm::has_identity(&dir),
                can_invite: farm::holds_ca_key(&dir),
                running,
                autostart,
                local,
                peers,
                counters,
                settings,
            })))
        }
        Request::Cache => Ok(Reply::Cache(ccache::disk_usage(&dir))),
        Request::Diagnostics => Ok(Reply::Diagnostics(doctor::diagnose(&doctor::gather(&dir)?))),
        Request::ClearCache => {
            ccache::clear(&dir)?;
            Ok(Reply::Done("Local compile cache cleared."))
        }
        Request::Start => {
            anyhow::ensure!(farm::has_identity(&dir), "no farm");
            if !daemon::node_running(&dir) {
                let target = service::current_target()?;
                service::Host::start_detached(&mut service::RealHost::new(dir), &target.daemon)?;
            }
            Ok(Reply::Done("Node start requested."))
        }
        Request::Stop => {
            daemon::stop_node(&dir, daemon::STOP_TIMEOUT)?;
            Ok(Reply::Done("Node stopped."))
        }
        Request::Startup(enabled) => {
            anyhow::ensure!(
                service::autostart_covers_data_dir(std::env::var_os("CRABFARM_HOME").as_deref()),
                "custom home"
            );
            let target = service::current_target()?;
            let mut host = service::RealHost::new(dir);
            if enabled {
                service::install(&mut host, &target)?;
            } else {
                service::uninstall(&mut host, &target)?;
            }
            Ok(Reply::Done("Startup configuration updated."))
        }
        Request::Setup { name, code } => {
            anyhow::ensure!(!farm::has_identity(&dir), "already in a farm");
            let _lock = node::NodeLock::acquire(&dir)?;
            if code.trim().is_empty() {
                farm::create(&dir, &name)?;
            } else {
                let code = farm::JoinCode::parse(&code)?;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let (identity, peers) = runtime.block_on(async {
                    tokio::time::timeout(Duration::from_secs(30), farm::join(&dir, &name, &code))
                        .await?
                })?;
                let mut book = discovery::PeerBook::load(&dir)?;
                book.merge(
                    &discovery::sanitize_gossip(&peers, discovery::is_loopback_peer(&code.addr)),
                    identity.node_id,
                );
                book.save(&dir)?;
            }
            Ok(Reply::Done("Farm configured. Start the node when ready."))
        }
        Request::Invite(address) => {
            let identity = farm::load(&dir)?.ok_or_else(|| anyhow::anyhow!("no farm"))?;
            anyhow::ensure!(
                identity.ca_key_der.is_some() && daemon::node_running(&dir),
                "creator node required"
            );
            let mut code = farm::JoinCode {
                token: [0; 16],
                cert_fp: farm::cert_fingerprint(&identity.node_cert_der),
                addr: address,
            };
            farm::JoinCode::parse(&code.encode())?;
            code.token = farm::Invites::load(&dir)?.issue(&dir)?;
            Ok(Reply::Invite(Zeroizing::new(code.encode())))
        }
    }
}
