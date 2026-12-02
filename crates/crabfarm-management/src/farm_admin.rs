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

    #[tokio::test]
    async fn switching_preserves_identity_when_name_invalid_or_node_locked() {
        let dir = tempfile::tempdir().unwrap();
        let original = create(dir.path(), "fixture").unwrap();
        let code = invite(dir.path(), "127.0.0.1:1".into()).unwrap();
        for name in ["", "bad\nname", &"x".repeat(65)] {
            assert!(join_another(dir.path(), name, &code).await.is_err());
            assert!(!dir.path().join("left-farms").exists());
        }
        let _lock = NodeLock::acquire(dir.path()).unwrap();
        assert!(join_another(dir.path(), "fixture", &code).await.is_err());
        assert!(!dir.path().join("left-farms").exists());
        assert_eq!(
            farm::load(dir.path()).unwrap().unwrap().node_id,
            original.node_id
        );
    }

    #[tokio::test]
    async fn failed_switch_keeps_old_identity_in_backup() {
        let dir = tempfile::tempdir().unwrap();
        let original = create(dir.path(), "fixture").unwrap();
        // Pick an unused loopback port: failure must not contact a real farm.
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let code = invite(dir.path(), socket.local_addr().unwrap().to_string()).unwrap();
        drop(socket);
        assert!(join_another(dir.path(), "fixture", &code).await.is_err());
        assert!(!farm::has_identity(dir.path()));
        let backup = std::fs::read_dir(dir.path().join("left-farms"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            farm::load(&backup).unwrap().unwrap().node_id,
            original.node_id
        );
    }
}
