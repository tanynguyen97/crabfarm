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
