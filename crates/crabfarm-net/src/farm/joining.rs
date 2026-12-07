//! Authenticated inviter and joiner exchanges with response consistency checks.

use super::{
    Identity, Invites, JoinCode, node_id_from_cert, node_name_from_cert, paths, random_bytes,
    validate_node_name,
};
use super::{sign_node_cert, unix_now};
use crate::proto::{Message, NodeId, PROTO_VERSION, PeerInfo};
use anyhow::{Context, bail, ensure};
use rcgen::{KeyPair, PKCS_ED25519};
use std::path::Path;
use std::time::Duration;
use tokio_rustls::rustls::pki_types::ServerName;

// ---------------------------------------------------------------- join: inviter

/// Inviter side of a join: validate the request, consume the token, sign.
/// Returns `JoinAccepted`, or an `Error` message (deliberately uniform for
/// bad/used/expired tokens so the answer is no oracle).
pub fn handle_join(
    id: &Identity,
    invites: &mut Invites,
    data_dir: &Path,
    request: &Message,
) -> anyhow::Result<Message> {
    let Message::JoinRequest {
        token,
        node_name,
        public_key,
    } = request
    else {
        return Ok(Message::Error {
            message: "expected a join request".into(),
        });
    };
    if id.ca_key_der.is_none() {
        return Ok(Message::Error {
            message: "this node cannot sign certificates".into(),
        });
    }
    // Validate the request shape before burning the single-use token.
    if validate_node_name(node_name).is_err() || public_key.len() != 32 {
        return Ok(Message::Error {
            message: "invalid join request".into(),
        });
    }
    if !invites.redeem(data_dir, token)? {
        return Ok(Message::Error {
            message: "invalid or expired invite".into(),
        });
    }
    let known_peers = crate::discovery::PeerBook::load(data_dir)?.peers;
    // The CA picks the id: a joiner must not be able to ask for a certificate
    // carrying an existing member's id.
    let node_id = loop {
        let candidate = NodeId(random_bytes());
        if candidate != id.node_id && !known_peers.iter().any(|p| p.node_id == candidate) {
            break candidate;
        }
    };
    let node_cert_der = sign_node_cert(id, node_name, node_id, public_key)?;
    Ok(Message::JoinAccepted {
        node_id,
        node_cert_der,
        ca_cert_der: id.ca_cert_der.clone(),
        known_peers,
        // `load` gives every CA node a key; the all-zero fallback cannot be
        // reached in practice and is refused by the joiner.
        cache_key: id.cache_key.unwrap_or([0; 32]),
    })
}

// ---------------------------------------------------------------- join: joiner

/// Check a `JoinAccepted` against what we asked for, then write the identity.
/// The CA cert comes from the pinned inviter, so the checks here are about
/// consistency: the certificate must be for our key and node id, issued by
/// the CA we were handed, and the CA must be a CA.
fn validate_join_response(
    node_name: &str,
    node_id: NodeId,
    node_kp: &KeyPair,
    node_cert_der: Vec<u8>,
    ca_cert_der: Vec<u8>,
    cache_key: [u8; 32],
) -> anyhow::Result<Identity> {
    {
        let (_, ca) = x509_parser::parse_x509_certificate(&ca_cert_der)
            .map_err(|e| anyhow::anyhow!("parse CA certificate: {e}"))?;
        let (_, node) = x509_parser::parse_x509_certificate(&node_cert_der)
            .map_err(|e| anyhow::anyhow!("parse node certificate: {e}"))?;
        ensure!(ca.is_ca(), "CA certificate is not a CA");
        ca.verify_signature(None)
            .map_err(|_| anyhow::anyhow!("CA certificate is not self-signed"))?;
        node.verify_signature(Some(ca.public_key()))
            .map_err(|_| anyhow::anyhow!("node certificate is not signed by the CA"))?;
        ensure!(
            node.public_key().subject_public_key.data.as_ref() == node_kp.public_key_raw(),
            "node certificate is for a different key"
        );
    }
    ensure!(
        node_id_from_cert(&node_cert_der)? == node_id,
        "node certificate is for a different node id"
    );
    ensure!(cache_key != [0; 32], "the inviter sent no cache key");
    let id = Identity {
        node_id,
        node_name: node_name.to_string(),
        node_key_der: node_kp.serialize_der(),
        node_cert_der,
        ca_cert_der,
        ca_key_der: None,
        blob_key: random_bytes(),
        cache_key: Some(cache_key),
    };
    Ok(id)
}

#[cfg(test)]
pub(crate) fn install_join_response(
    data_dir: &Path,
    node_name: &str,
    node_id: NodeId,
    node_kp: &KeyPair,
    node_cert_der: Vec<u8>,
    ca_cert_der: Vec<u8>,
    cache_key: [u8; 32],
) -> anyhow::Result<Identity> {
    let id = validate_join_response(
        node_name,
        node_id,
        node_kp,
        node_cert_der,
        ca_cert_der,
        cache_key,
    )?;
    id.write_files(data_dir)?;
    Ok(id)
}

/// Joiner side: connect to `code.addr`, pin the inviter cert by fingerprint,
/// send `JoinRequest`, receive `JoinAccepted`, write identity files. Returns
/// the identity and the peers the inviter knows (the inviter itself included).
pub async fn join(
    data_dir: &Path,
    node_name: &str,
    code: &JoinCode,
) -> anyhow::Result<(Identity, Vec<PeerInfo>)> {
    let (identity, peers) = prepare_join(data_dir, node_name, code).await?;
    identity.write_files(data_dir)?;
    Ok((identity, peers))
}

/// Fetch and validate identity and peer data without publishing membership.
pub async fn prepare_join(
    data_dir: &Path,
    node_name: &str,
    code: &JoinCode,
) -> anyhow::Result<(Identity, Vec<PeerInfo>)> {
    use crate::transport::FramedConn;
    validate_node_name(node_name)?;
    let p = paths(data_dir);
    ensure!(
        !p.node_crt.exists() && !p.ca_crt.exists(),
        "this machine is already in a farm (identity in {}); run `crabfarm farm leave` first to join another one",
        data_dir.display()
    );

    let node_kp = KeyPair::generate_for(&PKCS_ED25519)?;
    let cfg = crate::transport::join_client_config(code.cert_fp)?;
    let connect = async {
        let tcp = tokio::net::TcpStream::connect(&code.addr)
            .await
            .with_context(|| format!("connect to {}", code.addr))?;
        tcp.set_nodelay(true).ok();
        let name = ServerName::try_from("crabfarm.local").context("server name")?;
        tokio_rustls::TlsConnector::from(cfg)
            .connect(name, tcp)
            .await
            .context("TLS handshake (is the join code's fingerprint right?)")
    };
    let stream = tokio::time::timeout(Duration::from_secs(5), connect)
        .await
        .context("join connect timed out")??;
    let inviter_cert = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.to_vec())
        .context("inviter sent no certificate")?;
    let inviter_id = node_id_from_cert(&inviter_cert)?;
    let inviter_name = node_name_from_cert(&inviter_cert).unwrap_or_default();

    let mut conn = FramedConn::new(stream);
    conn.send(&Message::JoinRequest {
        token: code.token,
        node_name: node_name.to_string(),
        public_key: node_kp.public_key_raw().to_vec(),
    })
    .await?;
    let reply = tokio::time::timeout(Duration::from_secs(10), conn.recv())
        .await
        .context("join reply timed out")??;
    let (node_id, node_cert_der, ca_cert_der, mut known_peers, cache_key) = match reply {
        Some(Message::JoinAccepted {
            node_id,
            node_cert_der,
            ca_cert_der,
            known_peers,
            cache_key,
        }) => (node_id, node_cert_der, ca_cert_der, known_peers, cache_key),
        Some(Message::Error { message }) => {
            bail!("join refused: {}", crate::proto::log_safe(&message))
        }
        Some(_) => {
            bail!("unexpected reply to join request (this node speaks protocol {PROTO_VERSION})")
        }
        None => bail!("inviter closed the connection"),
    };
    let id = validate_join_response(
        node_name,
        node_id,
        &node_kp,
        node_cert_der,
        ca_cert_der,
        cache_key,
    )?;
    known_peers.retain(|p| p.node_id != inviter_id && p.node_id != id.node_id);
    known_peers.push(PeerInfo {
        node_id: inviter_id,
        node_name: inviter_name,
        addrs: vec![code.addr.clone()],
        last_seen: unix_now(),
    });
    Ok((id, known_peers))
}
