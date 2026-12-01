//! Shared setup policy; callers own presentation and whether to start a node.
use crate::{discovery, farm, node::NodeLock};
use std::{path::Path, time::Duration};

pub fn create(dir: &Path, name: &str) -> anyhow::Result<farm::Identity> {
    let _lock = NodeLock::acquire(dir)?;
    farm::create(dir, name)
}

pub async fn join(dir: &Path, name: &str, code: &farm::JoinCode) -> anyhow::Result<farm::Identity> {
    let _lock = NodeLock::acquire(dir)?;
    let (identity, peers) =
        tokio::time::timeout(Duration::from_secs(30), farm::join(dir, name, code)).await??;
    let mut book = discovery::PeerBook::load(dir)?;
    book.merge(
        &discovery::sanitize_gossip(&peers, discovery::is_loopback_peer(&code.addr)),
        identity.node_id,
    );
    book.save(dir)?;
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
mod tests {
    use super::*;
    #[test]
    fn setup_cannot_race_a_running_node() {
        let dir = tempfile::tempdir().unwrap();
        let _lock = NodeLock::acquire(dir.path()).unwrap();
        assert!(create(dir.path(), "fixture").is_err());
        assert!(!farm::has_identity(dir.path()));
    }
    #[test]
    fn invalid_invitation_does_not_consume_a_token() {
        let dir = tempfile::tempdir().unwrap();
        create(dir.path(), "fixture").unwrap();
        for _ in 0..40 {
            assert!(invite(dir.path(), "invalid".into()).is_err());
        }
        assert!(invite(dir.path(), "127.0.0.1:1234".into()).is_ok());
    }
}
