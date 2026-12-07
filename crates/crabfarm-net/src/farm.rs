//! Farm identity: CA, node certificates, invites and joining
//! (DESIGN section 3).

use crate::proto::NodeId;
use anyhow::Context;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How long an invite stays valid.
pub const INVITE_TTL_SECS: u64 = 10 * 60;
/// Upper bound for pending invites so a runaway script cannot grow the file.
const MAX_PENDING_INVITES: usize = 32;
const NODE_ID_URI_PREFIX: &str = "crabfarm:node:";
const MAX_NODE_NAME: usize = 64;
/// DER prefix of an Ed25519 SubjectPublicKeyInfo; the 32 raw key bytes follow.
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// Loaded identity of this node.
#[derive(Clone)]
pub struct Identity {
    pub node_id: NodeId,
    pub node_name: String,
    /// Ed25519 private key, PKCS#8 DER.
    pub node_key_der: Vec<u8>,
    pub node_cert_der: Vec<u8>,
    pub ca_cert_der: Vec<u8>,
    /// Present only on the farm creator.
    pub ca_key_der: Option<Vec<u8>>,
    /// Submitter blob key (DESIGN section 3, at rest).
    pub blob_key: [u8; 32],
    /// The farm's compile-cache secret (CF-28): the same on every member, made
    /// at `farm create` and handed out in `JoinAccepted`. `None` only on a node
    /// that joined before the cache existed; it then runs without the cache.
    pub cache_key: Option<[u8; 32]>,
}

// Hand-written so that keys can never end up in a log through `{:?}`.
impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("node_id", &self.node_id)
            .field("node_name", &self.node_name)
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// First 16 bytes of SHA-256(CA cert DER), lowercase hex.
    pub fn short_farm_id(&self) -> String {
        hex(&cert_fingerprint(&self.ca_cert_der))
    }
}

/// First 16 bytes of SHA-256 of a certificate's DER (join-code pin, farm id).
pub fn cert_fingerprint(der: &[u8]) -> [u8; 16] {
    let digest = Sha256::digest(der);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::fill(&mut b[..]);
    b
}

// ---------------------------------------------------------------- files

/// Write a secret file for the current user only (see `secfile`).
fn write_private(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    crate::secfile::write_private(path, data)
}

fn read_opt(path: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

fn read_req(path: &Path) -> anyhow::Result<Vec<u8>> {
    read_opt(path)?.with_context(|| format!("missing identity file {}", path.display()))
}

struct IdentityPaths {
    ca_crt: PathBuf,
    ca_key: PathBuf,
    node_key: PathBuf,
    node_crt: PathBuf,
    node_id: PathBuf,
    blob_key: PathBuf,
    cache_key: PathBuf,
}

fn paths(data_dir: &Path) -> IdentityPaths {
    IdentityPaths {
        ca_crt: data_dir.join("farm").join("ca.crt"),
        ca_key: data_dir.join("farm").join("ca.key"),
        node_key: data_dir.join("node.key"),
        node_crt: data_dir.join("node.crt"),
        node_id: data_dir.join("node.id"),
        blob_key: data_dir.join("blob.key"),
        cache_key: data_dir.join("cache.key"),
    }
}

mod certificates;
mod identity;
mod invites;
mod joining;

pub use certificates::{
    NodeCertSpec, node_id_from_cert, node_name_from_cert, sign_node_cert, sign_node_cert_with,
    validate_node_name,
};
pub use identity::{create, has_identity, holds_ca_key, leave, load};
pub use invites::{Invites, JoinCode};
#[cfg(test)]
use invites::{b32, invite_path};
#[cfg(test)]
use joining::install_join_response;
pub use joining::{handle_join, join, prepare_join};

#[cfg(test)]
use crate::proto::Message;
#[cfg(test)]
use rcgen::{KeyPair, PKCS_ED25519};
#[cfg(test)]
mod tests;
