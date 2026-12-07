//! Owner-only identity persistence, farm creation and reversible leaving.

use super::certificates::{
    ca_params, node_id_from_cert, node_name_from_cert, sign_node_cert, validate_node_name,
};
use super::{Identity, paths, random_bytes, read_opt, read_req, unix_now, write_private};
use crate::proto::NodeId;
use anyhow::{Context, ensure};
use rcgen::{KeyPair, PKCS_ED25519};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- create / load

impl Identity {
    /// Publish a new identity under the caller's home lock. The certificate is
    /// the commit marker; on error undo only paths published by this attempt.
    pub fn publish(
        &self,
        data_dir: &Path,
        book: Option<&crate::discovery::PeerBook>,
    ) -> anyhow::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let stage = data_dir.join(format!(".identity-{:016x}", rand::random::<u64>()));
        std::fs::create_dir(&stage)?;
        let mut published = Vec::new();
        let result = (|| {
            self.write_staged_files(&stage)?;
            if let Some(book) = book {
                book.save(&stage)?;
            }
            let paths = [
                "farm",
                "node.key",
                "blob.key",
                "cache.key",
                "node.id",
                "peers.toml",
                "node.crt",
            ];
            // Refuse existing files (including dangling links) before moving any.
            for name in paths {
                if stage.join(name).exists() {
                    match std::fs::symlink_metadata(data_dir.join(name)) {
                        Ok(_) => {
                            anyhow::bail!("identity publication destination is occupied: {name}")
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(error)
                                .with_context(|| format!("inspect destination {name}"));
                        }
                    }
                }
            }
            for name in paths {
                let source = stage.join(name);
                if !source.exists() {
                    continue;
                }
                let dest = data_dir.join(name);
                ensure!(
                    !dest.exists(),
                    "identity publication destination is occupied: {name}"
                );
                std::fs::rename(source, &dest).with_context(|| format!("publish {name}"))?;
                published.push((name, dest));
            }
            Ok(())
        })();
        if result.is_err() {
            for (name, dest) in published.into_iter().rev() {
                if let Err(error) = std::fs::rename(dest, stage.join(name)) {
                    tracing::warn!(
                        file = name,
                        "could not roll back identity publication: {error}"
                    );
                }
            }
        }
        if let Err(error) = std::fs::remove_dir_all(&stage) {
            tracing::warn!("could not remove staged identity files: {error}");
        }
        result
    }

    pub(super) fn write_files(&self, data_dir: &Path) -> anyhow::Result<()> {
        self.publish(data_dir, None)
    }

    fn write_staged_files(&self, data_dir: &Path) -> anyhow::Result<()> {
        let p = paths(data_dir);
        write_private(&p.ca_crt, &self.ca_cert_der)?;
        if let Some(k) = &self.ca_key_der {
            write_private(&p.ca_key, k)?;
        }
        write_private(&p.node_key, &self.node_key_der)?;
        write_private(&p.blob_key, &self.blob_key)?;
        if let Some(k) = &self.cache_key {
            write_private(&p.cache_key, k)?;
        }
        write_private(&p.node_id, self.node_id.to_hex().as_bytes())?;
        // Written last: its presence marks a complete identity (`load`).
        write_private(&p.node_crt, &self.node_cert_der)?;
        Ok(())
    }
}

/// Create a new farm in `data_dir` (fails if one exists): CA key + cert,
/// node key + cert signed by the CA, node id, blob key. Files owner-only.
pub fn create(data_dir: &Path, node_name: &str) -> anyhow::Result<Identity> {
    validate_node_name(node_name)?;
    let p = paths(data_dir);
    ensure!(
        !p.node_crt.exists() && !p.ca_crt.exists() && !p.ca_key.exists(),
        "a farm identity already exists in {} (`crabfarm farm leave` takes this machine out of its farm)",
        data_dir.display()
    );
    let ca_kp = KeyPair::generate_for(&PKCS_ED25519)?;
    let ca_cert_der = ca_params()?.self_signed(&ca_kp)?.der().to_vec();
    let node_kp = KeyPair::generate_for(&PKCS_ED25519)?;
    let mut id = Identity {
        node_id: NodeId(random_bytes()),
        node_name: node_name.to_string(),
        node_key_der: node_kp.serialize_der(),
        node_cert_der: Vec::new(),
        ca_cert_der,
        ca_key_der: Some(ca_kp.serialize_der()),
        blob_key: random_bytes(),
        cache_key: Some(random_bytes()),
    };
    id.node_cert_der = sign_node_cert(&id, node_name, id.node_id, node_kp.public_key_raw())?;
    id.write_files(data_dir)?;
    Ok(id)
}

/// Load the identity from `data_dir`; `Ok(None)` when not joined to a farm.
pub fn load(data_dir: &Path) -> anyhow::Result<Option<Identity>> {
    let p = paths(data_dir);
    let Some(node_cert_der) = read_opt(&p.node_crt)? else {
        return Ok(None);
    };
    let node_id_hex = String::from_utf8(read_req(&p.node_id)?).context("node.id is not text")?;
    let id_bytes = data_encoding::HEXLOWER
        .decode(node_id_hex.trim().as_bytes())
        .context("node.id is not hex")?;
    let node_id = NodeId(
        id_bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("node.id is not 16 bytes"))?,
    );
    let blob_key: [u8; 32] = read_req(&p.blob_key)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("blob.key is not 32 bytes"))?;
    let ca_key_der = read_opt(&p.ca_key)?;
    let mut cache_key: Option<[u8; 32]> = match read_opt(&p.cache_key)? {
        Some(b) => Some(
            b.try_into()
                .map_err(|_| anyhow::anyhow!("cache.key is not 32 bytes"))?,
        ),
        None => None,
    };
    // A farm created before the cache existed: its CA node makes the secret
    // once; other members get it only by joining again.
    if cache_key.is_none() && ca_key_der.is_some() {
        let k: [u8; 32] = random_bytes();
        write_private(&p.cache_key, &k)?;
        cache_key = Some(k);
    }
    let id = Identity {
        node_id,
        node_name: node_name_from_cert(&node_cert_der)?,
        node_key_der: read_req(&p.node_key)?,
        node_cert_der,
        ca_cert_der: read_req(&p.ca_crt)?,
        ca_key_der,
        blob_key,
        cache_key,
    };
    ensure!(
        node_id_from_cert(&id.node_cert_der)? == id.node_id,
        "node.id does not match the node certificate"
    );
    Ok(Some(id))
}

// ---------------------------------------------------------------- leave

/// Everything that ties `data_dir` to one farm, `node.crt` first: its absence
/// is what `load` reads as "not in a farm", so an interrupted leave can only
/// leave a machine that is out of the farm and can run `leave` again.
fn farm_entries(data_dir: &Path) -> Vec<PathBuf> {
    let p = paths(data_dir);
    vec![
        p.node_crt,
        p.node_key,
        p.node_id,
        p.blob_key,
        p.cache_key,
        data_dir.join("peers.toml"),
        data_dir.join("farm"),
    ]
}

/// Whether any part of a farm identity is in `data_dir` (also a half-written
/// or half-left one, which `load` and `join` would trip over).
pub fn has_identity(data_dir: &Path) -> bool {
    farm_entries(data_dir).iter().any(|p| p.exists())
}

/// Whether this machine created its farm: it holds the CA key, so it is the
/// only one that can invite.
pub fn holds_ca_key(data_dir: &Path) -> bool {
    paths(data_dir).ca_key.exists()
}

/// Take this machine out of its farm: move every identity file into a new
/// folder `data_dir/left-farms/<unix time>` and return it (`Ok(None)` when
/// there was nothing to move). Nothing is deleted; afterwards `create` and
/// `join` work again. The caller makes sure no node uses `data_dir`.
pub fn leave(data_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
    let present: Vec<PathBuf> = farm_entries(data_dir)
        .into_iter()
        .filter(|p| p.exists())
        .collect();
    if present.is_empty() {
        return Ok(None);
    }
    let parent = data_dir.join("left-farms");
    std::fs::create_dir_all(&parent).with_context(|| format!("create {}", parent.display()))?;
    let stamp = unix_now();
    let mut backup = None;
    for n in 0..100u32 {
        let dir = if n == 0 {
            parent.join(stamp.to_string())
        } else {
            parent.join(format!("{stamp}-{n}"))
        };
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                backup = Some(dir);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("create {}", dir.display())),
        }
    }
    let backup = backup.context("no free folder name under left-farms")?;
    for src in present {
        let name = src.file_name().context("identity path has no file name")?;
        let dst = backup.join(name);
        std::fs::rename(&src, &dst)
            .with_context(|| format!("move {} to {}", src.display(), dst.display()))?;
    }
    Ok(Some(backup))
}
