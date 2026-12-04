//! Join-code encoding and locked, expiring, single-use invitations.

use super::{INVITE_TTL_SECS, MAX_PENDING_INVITES, random_bytes, unix_now, write_private};
use super::{hex, read_opt};
use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
use subtle::ConstantTimeEq;

// ---------------------------------------------------------------- join code

/// A parsed join code `cf1-<token>-<fp>@<host>:<port>`.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinCode {
    pub token: [u8; 16],
    /// First 16 bytes of SHA-256 of the inviter's node cert DER.
    pub cert_fp: [u8; 16],
    pub addr: String,
}

/// The token is a bearer secret: `{:?}` must not print it.
impl std::fmt::Debug for JoinCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinCode")
            .field("token", &"<redacted>")
            .field("cert_fp", &b32(&self.cert_fp))
            .field("addr", &self.addr)
            .finish()
    }
}

pub(super) fn b32(bytes: &[u8]) -> String {
    data_encoding::BASE32_NOPAD
        .encode(bytes)
        .to_ascii_lowercase()
}

fn unb32_16(s: &str, what: &str) -> anyhow::Result<[u8; 16]> {
    let bytes = data_encoding::BASE32_NOPAD
        .decode(s.to_ascii_uppercase().as_bytes())
        .with_context(|| format!("join code {what} is not base32"))?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("join code {what} has the wrong length"))
}

impl JoinCode {
    pub fn encode(&self) -> String {
        format!(
            "cf1-{}-{}@{}",
            b32(&self.token),
            b32(&self.cert_fp),
            self.addr
        )
    }

    pub fn parse(s: &str) -> anyhow::Result<JoinCode> {
        let s = s.trim();
        let rest = s
            .strip_prefix("cf1-")
            .context("not a crabfarm join code (expected prefix cf1-)")?;
        let (head, addr) = rest.split_once('@').context("join code has no @address")?;
        let (token, fp) = head
            .split_once('-')
            .context("join code has no fingerprint")?;
        let (host, port) = addr
            .rsplit_once(':')
            .context("join code address needs host:port")?;
        ensure!(!host.is_empty(), "join code host is empty");
        ensure!(
            !addr.chars().any(|c| c.is_whitespace() || c == '@'),
            "join code address contains invalid characters"
        );
        ensure!(
            port.parse::<u16>().is_ok_and(|p| p != 0),
            "join code port is invalid"
        );
        Ok(JoinCode {
            token: unb32_16(token, "token")?,
            cert_fp: unb32_16(fp, "fingerprint")?,
            addr: addr.to_string(),
        })
    }
}

// ---------------------------------------------------------------- invites

#[derive(Serialize, Deserialize, Clone, Debug)]
struct InviteEntry {
    /// SHA-256 of the token, hex: the file never holds a redeemable token.
    hash: String,
    /// Unix seconds.
    expires: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct InviteFile {
    #[serde(default)]
    invites: Vec<InviteEntry>,
}

/// Pending invites held by the inviting node in memory (and in
/// `farm/invites.toml` so `crabfarm farm invite` can talk to a running node:
/// the CLI writes the invite file, the node reads it on each join attempt).
/// Every load-modify-save runs under an exclusive lock on `invites.lock`, so
/// the CLI (`issue`) and the node (`redeem`) never lose each other's update and
/// a token cannot be redeemed twice by racing processes.
#[derive(Default)]
pub struct Invites {
    entries: Vec<InviteEntry>,
}

pub(super) fn invite_path(data_dir: &Path) -> PathBuf {
    data_dir.join("farm").join("invites.toml")
}

/// Exclusive advisory lock on `farm/invites.lock`, released on drop (or when
/// the process dies). Waits up to 10 s: the critical section is a tiny file
/// read and replace.
struct InviteLock(std::fs::File);

impl InviteLock {
    fn acquire(data_dir: &Path) -> anyhow::Result<InviteLock> {
        let path = data_dir.join("farm").join("invites.lock");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("open {}", path.display()))?;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(InviteLock(file)),
                Err(std::fs::TryLockError::WouldBlock) => {
                    ensure!(
                        std::time::Instant::now() < deadline,
                        "timed out waiting for the invite lock"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e).context("lock invites"),
            }
        }
    }
}

impl Drop for InviteLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn token_hash(token: &[u8; 16]) -> [u8; 32] {
    Sha256::digest(token).into()
}

impl Invites {
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    fn reload(&mut self, data_dir: &Path, now: u64) -> anyhow::Result<()> {
        let path = invite_path(data_dir);
        let file: InviteFile = match read_opt(&path)? {
            Some(b) => {
                toml::from_str(std::str::from_utf8(&b).context("invites.toml is not UTF-8")?)
                    .with_context(|| format!("parse {}", path.display()))?
            }
            None => InviteFile::default(),
        };
        self.entries = file.invites;
        // Expired invites are dropped here, so no later code path can redeem one.
        self.entries.retain(|e| e.expires > now);
        Ok(())
    }

    fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        let text = toml::to_string(&InviteFile {
            invites: self.entries.clone(),
        })?;
        write_private(&invite_path(data_dir), text.as_bytes())
    }

    pub fn load(data_dir: &Path) -> anyhow::Result<Invites> {
        let mut i = Invites::default();
        i.reload(data_dir, unix_now())?;
        Ok(i)
    }

    /// Create a single-use token valid for 10 minutes and persist it.
    pub fn issue(&mut self, data_dir: &Path) -> anyhow::Result<[u8; 16]> {
        self.issue_at(data_dir, unix_now())
    }

    pub(crate) fn issue_at(&mut self, data_dir: &Path, now: u64) -> anyhow::Result<[u8; 16]> {
        let _lock = InviteLock::acquire(data_dir)?;
        self.reload(data_dir, now)?;
        ensure!(
            self.entries.len() < MAX_PENDING_INVITES,
            "too many pending invites"
        );
        let token: [u8; 16] = random_bytes();
        self.entries.push(InviteEntry {
            hash: hex(&token_hash(&token)),
            expires: now + INVITE_TTL_SECS,
        });
        self.save(data_dir)?;
        Ok(token)
    }

    /// Constant-time check; consumes the token on success. Reloads from disk first.
    pub fn redeem(&mut self, data_dir: &Path, token: &[u8; 16]) -> anyhow::Result<bool> {
        self.redeem_at(data_dir, token, unix_now())
    }

    pub(crate) fn redeem_at(
        &mut self,
        data_dir: &Path,
        token: &[u8; 16],
        now: u64,
    ) -> anyhow::Result<bool> {
        let _lock = InviteLock::acquire(data_dir)?;
        self.reload(data_dir, now)?;
        let want = hex(&token_hash(token));
        // Compare against every entry without early exit so timing does not
        // reveal which entry (if any) matched.
        let mut hit: Option<usize> = None;
        for (i, e) in self.entries.iter().enumerate() {
            if bool::from(e.hash.as_bytes().ct_eq(want.as_bytes())) {
                hit = Some(i);
            }
        }
        let Some(i) = hit else { return Ok(false) };
        self.entries.remove(i);
        self.save(data_dir)?;
        Ok(true)
    }
}
