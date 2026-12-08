//! Shared setup policy; callers own presentation and whether to start a node.
use crate::{discovery, farm, node::NodeLock};
use std::{path::Path, time::Duration};

pub fn create(dir: &Path, name: &str) -> anyhow::Result<farm::Identity> {
    let _lock = NodeLock::acquire(dir)?;
    farm::create(dir, name)
}

pub async fn join(dir: &Path, name: &str, code: &farm::JoinCode) -> anyhow::Result<farm::Identity> {
    let _lock = NodeLock::acquire(dir)?;
    join_locked(dir, name, code).await
}

/// Explicitly switch farms while the node is stopped. The previous identity is
/// retained under left-farms; a failed join does not silently restore it.
pub async fn join_another(
    dir: &Path,
    name: &str,
    code: &farm::JoinCode,
) -> anyhow::Result<farm::Identity> {
    farm::validate_node_name(name)?;
    let _lock = NodeLock::acquire(dir)?;
    farm::leave(dir)?;
    join_locked(dir, name, code).await
}

async fn join_locked(
    dir: &Path,
    name: &str,
    code: &farm::JoinCode,
) -> anyhow::Result<farm::Identity> {
    let (identity, peers) =
        tokio::time::timeout(Duration::from_secs(30), farm::prepare_join(dir, name, code))
            .await??;
    // Join starts a new membership; peer discovery belongs to that identity.
    let mut book = discovery::PeerBook::default();
    book.merge(
        &discovery::sanitize_gossip(&peers, discovery::is_loopback_peer(&code.addr)),
        identity.node_id,
    );
    identity.publish(dir, Some(&book))?;
    Ok(identity)
}

/// Local invitation choices using the running node's actual bind, or the saved
/// listen address when stopped. Detection does not test remote reachability.
pub fn invite_addresses(data_dir: &Path, configured: &str, running: bool) -> Vec<String> {
    let bound = running
        .then(|| std::fs::read_to_string(data_dir.join("listen.addr")).ok())
        .flatten();
    let interfaces = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|interface| interface.ip());
    suggested_invite_addresses(bound.as_deref(), configured, interfaces)
}

fn suggested_invite_addresses(
    bound: Option<&str>,
    configured: &str,
    interfaces: impl IntoIterator<Item = std::net::IpAddr>,
) -> Vec<String> {
    let listen = bound
        .and_then(|value| value.trim().parse::<std::net::SocketAddr>().ok())
        .or_else(|| configured.trim().parse().ok());
    let Some(listen) = listen else {
        // Hostnames are an explicit user configuration, never learned from peers.
        let address = configured.trim();
        let code = farm::JoinCode {
            token: [0; 16],
            cert_fp: [0; 16],
            addr: address.to_string(),
        };
        return if farm::JoinCode::parse(&code.encode()).is_ok()
            && !discovery::is_loopback_peer(address)
        {
            vec![address.to_string()]
        } else {
            Vec::new()
        };
    };
    if listen.port() == 0 {
        return Vec::new();
    }
    if !listen.ip().is_unspecified() {
        let address = listen.to_string();
        return if discovery::gossip_addr_ok(&address, false) {
            vec![address]
        } else {
            Vec::new()
        };
    }
    let mut addresses: Vec<_> = interfaces
        .into_iter()
        .filter(|ip| ip.is_ipv4() == listen.is_ipv4())
        .map(|ip| std::net::SocketAddr::new(ip, listen.port()).to_string())
        .filter(|address| discovery::gossip_addr_ok(address, false))
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}

pub fn invite(dir: &Path, address: String) -> anyhow::Result<farm::JoinCode> {
    let identity = farm::load(dir)?.ok_or_else(|| anyhow::anyhow!("not in a farm"))?;
    anyhow::ensure!(identity.ca_key_der.is_some(), "creator node required");
    let mut code = farm::JoinCode {
        token: [0; 16],
        cert_fp: farm::cert_fingerprint(&identity.node_cert_der),
        addr: address,
    };
    farm::JoinCode::parse(&code.encode())?;
    code.token = farm::Invites::load(dir)?.issue(dir)?;
    Ok(code)
}

#[cfg(test)]
mod tests;
