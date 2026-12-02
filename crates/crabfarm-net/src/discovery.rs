//! Peer discovery: mDNS, static peers, gossip persistence
//! (DESIGN section 4).

use crate::proto::{NodeId, PROTO_VERSION, PeerInfo};
use anyhow::Context;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

/// Gossip comes from farm members, but a buggy one must not grow the book
/// without bound.
const MAX_ADDRS_PER_PEER: usize = 16;
const MAX_PEERS: usize = 1024;
pub const MDNS_SERVICE: &str = "_crabfarm._tcp.local.";
/// mDNS is unauthenticated multicast (the farm id in `f=` is readable by
/// everyone on the LAN), so everything it feeds is bounded: the queue between
/// the mDNS thread and the node, the candidates kept, and the connect rate.
pub const MDNS_FOUND_QUEUE: usize = 64;
pub const MAX_MDNS_CANDIDATES: usize = 64;
/// One connection attempt per candidate per this long.
pub const MDNS_RETRY_INTERVAL: Duration = Duration::from_secs(30);
/// New candidate connects per second, over all candidates.
pub const MDNS_CONNECTS_PER_SEC: usize = 4;
/// Addresses taken from one resolved service.
const MAX_ADDRS_PER_SERVICE: usize = 8;

struct Candidate {
    instance: String,
    addr: String,
    /// A TLS handshake with this address proved a farm member.
    verified: bool,
}

/// The mDNS-learned candidates this node keeps, deduplicated by
/// (instance, addr) and capped. When full, a new candidate replaces the oldest
/// one that never proved to be a farm member; if all are verified it is dropped.
#[derive(Default)]
pub struct CandidateSet {
    entries: VecDeque<Candidate>,
}

impl CandidateSet {
    /// True when (instance, addr) is kept after the call (already known or
    /// newly added); false when it was dropped.
    pub fn offer(&mut self, instance: &str, addr: &str) -> bool {
        if self
            .entries
            .iter()
            .any(|c| c.instance == instance && c.addr == addr)
        {
            return true;
        }
        if self.entries.len() >= MAX_MDNS_CANDIDATES {
            let Some(i) = self.entries.iter().position(|c| !c.verified) else {
                return false;
            };
            self.entries.remove(i);
        }
        self.entries.push_back(Candidate {
            instance: instance.to_string(),
            addr: addr.to_string(),
            verified: false,
        });
        true
    }

    pub fn mark_verified(&mut self, instance: &str, addr: &str) {
        if let Some(c) = self
            .entries
            .iter_mut()
            .find(|c| c.instance == instance && c.addr == addr)
        {
            c.verified = true;
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Rate limit of connection attempts to mDNS candidates: one per candidate per
/// [`MDNS_RETRY_INTERVAL`], at most [`MDNS_CONNECTS_PER_SEC`] per second overall.
#[derive(Default)]
pub struct ConnectLimiter {
    last: HashMap<(String, String), Instant>,
    recent: VecDeque<Instant>,
}

impl ConnectLimiter {
    /// True when an attempt may start now; the attempt is then counted.
    pub fn allow(&mut self, instance: &str, addr: &str, now: Instant) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1))
        {
            self.recent.pop_front();
        }
        let key = (instance.to_string(), addr.to_string());
        if self
            .last
            .get(&key)
            .is_some_and(|t| now.duration_since(*t) < MDNS_RETRY_INTERVAL)
        {
            return false;
        }
        if self.recent.len() >= MDNS_CONNECTS_PER_SEC {
            return false;
        }
        if self.last.len() >= 4 * MAX_MDNS_CANDIDATES {
            self.last
                .retain(|_, t| now.duration_since(*t) < MDNS_RETRY_INTERVAL);
        }
        self.recent.push_back(now);
        self.last.insert(key, now);
        true
    }
}

/// True when `addr` (`ip:port`) is somewhere another machine can be reached
/// (CF-19). Gossip and mDNS come from the network, so only IP literals with a
/// real port are taken: no host names (they could resolve to anything), no
/// unspecified (`0.0.0.0`, `::`), multicast or broadcast address, and no
/// loopback address unless `allow_loopback` (a farm on one machine).
pub fn gossip_addr_ok(addr: &str, allow_loopback: bool) -> bool {
    let Ok(sa) = addr.parse::<std::net::SocketAddr>() else {
        return false;
    };
    // `::ffff:a.b.c.d` is the IPv4 address a.b.c.d for every rule below.
    let ip = match sa.ip() {
        std::net::IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map_or(std::net::IpAddr::V6(v6), std::net::IpAddr::V4),
        v4 => v4,
    };
    if sa.port() == 0 || ip.is_unspecified() || ip.is_multicast() || is_link_local_or_metadata(ip) {
        return false;
    }
    if let std::net::IpAddr::V4(v4) = ip
        && v4.is_broadcast()
    {
        return false;
    }
    allow_loopback || !ip.is_loopback()
}

/// Link-local addresses (169.254.0.0/16, fe80::/10), which also hold the usual
/// cloud metadata service (169.254.169.254), and the metadata addresses of the
/// providers that use other ranges: a gossiped address must not make this node
/// connect to those (CF-25).
fn is_link_local_or_metadata(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    match ip {
        IpAddr::V4(v4) => {
            v4.is_link_local()
                // Alibaba Cloud, Oracle Cloud.
                || v4 == Ipv4Addr::new(100, 100, 100, 200)
                || v4 == Ipv4Addr::new(192, 0, 0, 192)
        }
        IpAddr::V6(v6) => {
            (v6.segments()[0] & 0xffc0) == 0xfe80
                // AWS IMDS over IPv6.
                || v6 == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)
        }
    }
}

/// True when a configured peer address (`host:port`) is on this machine: the
/// farm is local (tests, several nodes on one PC), so its loopback addresses
/// are meant.
pub fn is_loopback_peer(addr: &str) -> bool {
    match addr.parse::<std::net::SocketAddr>() {
        Ok(sa) => sa.ip().is_loopback(),
        Err(_) => addr
            .rsplit_once(':')
            .is_some_and(|(h, _)| h.eq_ignore_ascii_case("localhost")),
    }
}

/// `peers` with every address that fails [`gossip_addr_ok`] removed.
pub fn sanitize_gossip(peers: &[PeerInfo], allow_loopback: bool) -> Vec<PeerInfo> {
    peers
        .iter()
        .map(|p| PeerInfo {
            addrs: p
                .addrs
                .iter()
                .filter(|a| gossip_addr_ok(a, allow_loopback))
                .cloned()
                .collect(),
            ..p.clone()
        })
        .collect()
}

/// Known peers, persisted in `peers.toml`.
#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PeerBook {
    #[serde(default)]
    pub peers: Vec<PeerInfo>,
}

impl PeerBook {
    /// A missing file is an empty book.
    pub fn load(data_dir: &Path) -> anyhow::Result<PeerBook> {
        let path = data_dir.join("peers.toml");
        match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("parse {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PeerBook::default()),
            Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
        }
    }

    pub fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        let path = data_dir.join("peers.toml");
        std::fs::create_dir_all(data_dir)
            .with_context(|| format!("create {}", data_dir.display()))?;
        let text = toml::to_string(self).context("encode peers")?;
        // Replace atomically: a node killed mid-write must not corrupt the book.
        let tmp = data_dir.join("peers.toml.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("write {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("replace {}", path.display()))?;
        Ok(())
    }

    /// Merge gossip: union addresses, keep max last_seen, never add `self_id`.
    /// Returns true when the book changed.
    pub fn merge(&mut self, incoming: &[PeerInfo], self_id: NodeId) -> bool {
        let mut changed = false;
        for inc in incoming {
            if inc.node_id == self_id {
                continue;
            }
            let full = self.peers.len() >= MAX_PEERS;
            match self.peers.iter_mut().find(|p| p.node_id == inc.node_id) {
                Some(known) => {
                    for a in &inc.addrs {
                        if !known.addrs.contains(a) && known.addrs.len() < MAX_ADDRS_PER_PEER {
                            known.addrs.push(a.clone());
                            changed = true;
                        }
                    }
                    if inc.last_seen > known.last_seen {
                        known.last_seen = inc.last_seen;
                        // The freshest report also has the freshest name.
                        if known.node_name != inc.node_name {
                            known.node_name = inc.node_name.clone();
                        }
                        changed = true;
                    }
                }
                None if !full => {
                    let mut p = inc.clone();
                    let mut seen = std::collections::HashSet::new();
                    p.addrs.retain(|a| seen.insert(a.clone()));
                    p.addrs.truncate(MAX_ADDRS_PER_PEER);
                    self.peers.push(p);
                    changed = true;
                }
                None => {}
            }
        }
        changed
    }
}

/// mDNS advertisement + browsing for `_crabfarm._tcp.local.` filtered by
/// short farm id. Found peers arrive on the bounded channel as
/// `(node id hex, addr)`; when it is full the event is dropped.
pub struct Mdns {
    daemon: mdns_sd::ServiceDaemon,
    fullname: String,
}

impl Mdns {
    pub fn start(
        node_id: NodeId,
        short_farm_id: &str,
        port: u16,
        found: tokio::sync::mpsc::Sender<(String, String)>,
    ) -> anyhow::Result<Mdns> {
        let daemon = mdns_sd::ServiceDaemon::new().context("start mDNS daemon")?;
        let own = node_id.to_hex();
        let host = format!("crabfarm-{}.local.", &own[..12]);
        let version = PROTO_VERSION.to_string();
        // Empty address + addr_auto: the daemon advertises every local interface.
        let info = mdns_sd::ServiceInfo::new(
            MDNS_SERVICE,
            &own,
            &host,
            "",
            port,
            &[("f", short_farm_id), ("v", version.as_str())][..],
        )
        .context("build mDNS service info")?
        .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        daemon.register(info).context("register mDNS service")?;
        let events = daemon.browse(MDNS_SERVICE).context("browse mDNS")?;

        let farm = short_farm_id.to_string();
        // mdns-sd hands out a blocking channel, so a plain thread forwards it.
        // The thread ends when the daemon shuts down (channel closes) or the
        // consumer drops its receiver.
        std::thread::Builder::new()
            .name("crabfarm-mdns".into())
            .spawn(move || {
                while let Ok(ev) = events.recv() {
                    let mdns_sd::ServiceEvent::ServiceResolved(svc) = ev else {
                        continue;
                    };
                    if svc.get_property_val_str("f") != Some(farm.as_str()) {
                        continue;
                    }
                    // The instance name is the node id; anything else is not ours.
                    let Some(instance) =
                        svc.get_fullname().strip_suffix(&format!(".{MDNS_SERVICE}"))
                    else {
                        continue;
                    };
                    if instance == own
                        || instance.len() != 32
                        || !instance.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        continue;
                    }
                    for ip in svc.get_addresses().iter().take(MAX_ADDRS_PER_SERVICE) {
                        let ip = ip.to_ip_addr();
                        let addr = match ip {
                            std::net::IpAddr::V4(v4) => format!("{v4}:{}", svc.get_port()),
                            std::net::IpAddr::V6(v6) => format!("[{v6}]:{}", svc.get_port()),
                        };
                        // Unauthenticated multicast: never loopback and the like (CF-19).
                        if !gossip_addr_ok(&addr, false) {
                            continue;
                        }
                        match found.try_send((instance.to_string(), addr)) {
                            Ok(()) => {}
                            // Flooded or slow consumer: drop, never block or grow.
                            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {}
                            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => return,
                        }
                    }
                }
            })
            .context("spawn mDNS thread")?;
        Ok(Mdns { daemon, fullname })
    }

    /// Withdraw the advertisement and stop the daemon.
    pub fn stop(self) {
        // Best effort: the process is usually exiting anyway.
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests;
