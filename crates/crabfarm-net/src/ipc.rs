//! Local IPC between wrappers / CLI commands and the node (DESIGN section 3):
//! plain TCP on `127.0.0.1` with a random token. The port is in `ipc.port`,
//! the token in `ipc.token` (both in the data dir, rewritten at every node
//! start). The first frame must be `IpcAuth`.

use crate::proto::{Message, PROTO_VERSION};
use crate::transport::FramedConn;
use anyhow::Context;
use std::path::{Path, PathBuf};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};

/// A wrapper must not slow a build down when the node is gone.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(200);
const AUTH_TIMEOUT: Duration = Duration::from_secs(2);
/// The node sends `Message::Keepalive` this often while a `Submit` is in flight.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// A wrapper that heard nothing from the node for this long runs rustc itself
/// (a node that is hung or gone must not hang the build).
pub const NODE_SILENCE_LIMIT: Duration = Duration::from_secs(30);
/// `IpcAuth` is 34 bytes; nothing bigger is accepted before authentication.
const AUTH_MAX_FRAME: usize = 256;

pub fn port_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ipc.port")
}

pub fn token_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ipc.token")
}

/// Discovery for the shutdown-only endpoint served while the node starts.
/// Deliberately separate from [`port_path`]: `ipc.port` remains the
/// readiness marker (published only when the full listener serves), and
/// only the authenticated stop path reads these files.
pub fn startup_port_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ipc-startup.port")
}

pub fn startup_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ipc-startup.token")
}

/// How long one wrapper's finding that the node is unresponsive makes later
/// wrappers skip the node (CF-25).
pub const UNRESPONSIVE_TTL: Duration = Duration::from_secs(180);

/// The marker a wrapper writes after the node stayed silent for
/// [`NODE_SILENCE_LIMIT`]: its content is the unix second it expires.
pub fn unresponsive_path(data_dir: &Path) -> PathBuf {
    data_dir.join("node-unresponsive")
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Record that the node did not answer (atomic: a temporary file renamed over
/// the marker, so a reader never sees half of it). Best effort.
pub fn mark_unresponsive(data_dir: &Path) {
    let path = unresponsive_path(data_dir);
    let tmp = path.with_extension("tmp");
    let until = unix_secs() + UNRESPONSIVE_TTL.as_secs();
    if std::fs::write(&tmp, until.to_string()).is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// When the marker expires (unix seconds), or `None` when there is none, it is
/// expired, or its content is not a plausible expiry (a leftover or a
/// hand-written file must not switch the farm off for long).
pub fn unresponsive_until(data_dir: &Path) -> Option<u64> {
    unresponsive_until_at(data_dir, unix_secs())
}

fn unresponsive_until_at(data_dir: &Path, now: u64) -> Option<u64> {
    let text = std::fs::read_to_string(unresponsive_path(data_dir)).ok()?;
    let until: u64 = text.trim().parse().ok()?;
    (until > now && until <= now + UNRESPONSIVE_TTL.as_secs()).then_some(until)
}

/// The node answers: forget an earlier finding that it did not.
pub fn clear_unresponsive(data_dir: &Path) {
    let _ = std::fs::remove_file(unresponsive_path(data_dir));
}

/// Write a file other users must not read (see `secfile`).
pub fn write_private(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    crate::secfile::write_private(path, data)
}

/// Server side: bind a loopback port, generate a fresh token and publish both.
/// The old port file is removed first so a wrapper never reads a stale pair.
pub async fn bind(data_dir: &Path) -> anyhow::Result<(TcpListener, [u8; 32])> {
    // A node that starts is answering: whatever an earlier wrapper found is stale.
    bind_files(&port_path(data_dir), &token_path(data_dir), true).await
}

/// Server side: like [`bind`], but publishes the startup discovery files
/// (see [`startup_port_path`]) and leaves any unresponsive marker alone:
/// the node is not answering work yet.
pub async fn bind_startup(data_dir: &Path) -> anyhow::Result<(TcpListener, [u8; 32])> {
    bind_files(
        &startup_port_path(data_dir),
        &startup_token_path(data_dir),
        false,
    )
    .await
}

async fn bind_files(
    port_file: &Path,
    token_file: &Path,
    clear_stale: bool,
) -> anyhow::Result<(TcpListener, [u8; 32])> {
    let _ = std::fs::remove_file(port_file);
    if clear_stale {
        // The data dir is the parent of both files.
        if let Some(data_dir) = port_file.parent() {
            clear_unresponsive(data_dir);
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("bind IPC port")?;
    let port = listener.local_addr().context("IPC address")?.port();
    let mut token = [0u8; 32];
    rand::fill(&mut token[..]);
    write_private(token_file, &token)?;
    // Written last: its presence means the token is already in place.
    write_private(port_file, port.to_string().as_bytes())?;
    Ok((listener, token))
}

/// Remove the published port (node shutdown) so wrappers skip the connect.
pub fn unpublish(data_dir: &Path) {
    let _ = std::fs::remove_file(port_path(data_dir));
}

/// Remove the startup discovery file (startup finished or node stopped).
pub fn unpublish_startup(data_dir: &Path) {
    let _ = std::fs::remove_file(startup_port_path(data_dir));
}

/// What the first frame of a local IPC connection said.
#[derive(Debug, PartialEq, Eq)]
pub enum Auth {
    /// The right token and the node's protocol version.
    Accepted,
    /// Not a valid `IpcAuth`, or the wrong token.
    Refused,
    /// The right token, spoken by a wrapper of another protocol version:
    /// `Some(version)`, or `None` for the frame older versions sent (no
    /// version in it). The node answers with an error and closes.
    OtherVersion(Option<u16>),
}

/// The text the node sends a wrapper of another protocol version.
pub fn version_error(theirs: Option<u16>) -> String {
    let them = theirs.map_or("an older protocol".to_string(), |v| format!("protocol {v}"));
    format!(
        "this node speaks protocol {PROTO_VERSION}, the wrapper speaks {them}: \
         update crabfarm so that the node and the wrapper are the same version"
    )
}

/// Server side: the first frame must be `IpcAuth` with the right token and
/// this node's protocol version. The token is checked first, so a process
/// that does not know it learns nothing, not even the version.
pub async fn authenticate(conn: &mut FramedConn<TcpStream>, token: &[u8; 32]) -> Auth {
    let first = tokio::time::timeout(AUTH_TIMEOUT, conn.recv_raw(AUTH_MAX_FRAME)).await;
    let Ok(Ok(Some(raw))) = first else {
        return Auth::Refused;
    };
    classify(&raw, token)
}

fn classify(raw: &[u8], token: &[u8; 32]) -> Auth {
    if let Ok(Message::IpcAuth { token: got, proto }) = postcard::from_bytes::<Message>(raw) {
        return if !bool::from(got.ct_eq(token)) {
            Auth::Refused
        } else if proto == PROTO_VERSION {
            Auth::Accepted
        } else {
            Auth::OtherVersion(Some(proto))
        };
    }
    // The frame of the versions before 6: the variant tag and the token, no
    // version. Its token is checked like any other.
    let tag = postcard::to_stdvec(&Message::IpcAuth {
        token: [0; 32],
        proto: 0,
    })
    .ok()
    .and_then(|b| b.first().copied());
    match (raw.split_first(), tag) {
        (Some((t, rest)), Some(tag)) if *t == tag && rest.len() == 32 => {
            if bool::from(rest.ct_eq(token)) {
                Auth::OtherVersion(None)
            } else {
                Auth::Refused
            }
        }
        _ => Auth::Refused,
    }
}

/// Outcome of reading the next IPC frame within a silence limit.
#[derive(Debug)]
pub enum Recv {
    Frame(Box<Message>),
    /// The node closed or reset the connection before sending a frame.
    Closed,
    /// No frame arrived within the silence limit (the node appears hung).
    TimedOut,
}

/// Client side: the next frame, distinguishing a closed connection from a
/// silence timeout (CF-44: only an actual timeout marks the node unresponsive).
/// The connection must not be used again after `Closed` or `TimedOut`.
pub async fn recv_outcome(conn: &mut FramedConn<TcpStream>, limit: Duration) -> Recv {
    match tokio::time::timeout(limit, conn.recv()).await {
        Ok(Ok(Some(m))) => Recv::Frame(Box::new(m)),
        Ok(_) => Recv::Closed,
        Err(_) => Recv::TimedOut,
    }
}

/// Client side: the next frame, or `None` when the node ended the connection,
/// broke the framing, or stayed silent for `limit` (a `Keepalive` counts as a
/// frame: callers skip it and call again). The connection must not be used
/// again after `None` (a timed-out read is not cancel-safe).
pub async fn recv_within(conn: &mut FramedConn<TcpStream>, limit: Duration) -> Option<Message> {
    match recv_outcome(conn, limit).await {
        Recv::Frame(m) => Some(*m),
        Recv::Closed | Recv::TimedOut => None,
    }
}

/// Client side: connect within 200 ms and authenticate. `Err` means "no node
/// reachable"; wrappers then run rustc locally.
pub async fn connect(data_dir: &Path) -> anyhow::Result<FramedConn<TcpStream>> {
    connect_version(data_dir, PROTO_VERSION).await
}

/// Client side: connect to the shutdown-only startup endpoint (see
/// [`startup_port_path`]). Only the stop path uses this; wrappers and
/// status keep using [`connect`], which stays unpublished until ready.
pub async fn connect_startup(data_dir: &Path) -> anyhow::Result<FramedConn<TcpStream>> {
    connect_at(
        &startup_port_path(data_dir),
        &startup_token_path(data_dir),
        PROTO_VERSION,
    )
    .await
}

async fn connect_version(data_dir: &Path, protocol: u16) -> anyhow::Result<FramedConn<TcpStream>> {
    connect_at(&port_path(data_dir), &token_path(data_dir), protocol).await
}

async fn connect_at(
    port_file: &Path,
    token_file: &Path,
    protocol: u16,
) -> anyhow::Result<FramedConn<TcpStream>> {
    let port: u16 = std::fs::read_to_string(port_file)
        .context("no ipc.port (node not running)")?
        .trim()
        .parse()
        .context("ipc.port is not a port number")?;
    let token: [u8; 32] = std::fs::read(token_file)
        .context("no ipc.token")?
        .try_into()
        .map_err(|_| anyhow::anyhow!("ipc.token is not 32 bytes"))?;
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(("127.0.0.1", port)))
        .await
        .context("IPC connect timed out")?
        .context("IPC connect refused")?;
    tcp.set_nodelay(true).ok();
    let mut conn = FramedConn::with_protocol(tcp, protocol);
    conn.send(&Message::IpcAuth {
        token,
        proto: protocol,
    })
    .await?;
    Ok(conn)
}

/// Read-only observations of current nodes and the audited protocol-7 through -16 schemas.
/// The connection stays private so the older authentication cannot be reused for
/// compiler submissions, shutdown, or other commands with different contracts.
#[derive(Default)]
pub struct Observer {
    conn: Option<FramedConn<TcpStream>>,
}

impl Observer {
    pub async fn status(&mut self, data_dir: &Path) -> Option<Message> {
        self.query(data_dir, Message::QueryStatus).await
    }

    pub async fn activity(&mut self, data_dir: &Path) -> Option<Message> {
        self.query(data_dir, Message::QueryActivity).await
    }

    /// Pair activity with the preceding status on the same connection. If the
    /// node goes away, don't associate a replacement node's jobs with old status.
    pub async fn activity_on_connection(&mut self) -> Option<Message> {
        self.query_connected(&Message::QueryActivity).await
    }

    async fn query_connected(&mut self, request: &Message) -> Option<Message> {
        let reply = self.exchange(request).await;
        if !reply
            .as_ref()
            .is_some_and(|reply| Self::expected(request, reply))
        {
            self.conn = None;
            return None;
        }
        reply
    }

    async fn exchange(&mut self, request: &Message) -> Option<Message> {
        let conn = self.conn.as_mut()?;
        tokio::time::timeout(Duration::from_secs(3), async {
            conn.send(request).await.ok()?;
            conn.recv().await.ok()?
        })
        .await
        .ok()?
    }

    fn expected(request: &Message, reply: &Message) -> bool {
        matches!(
            (request, reply),
            (Message::QueryStatus, Message::FarmStatus { .. })
                | (Message::QueryActivity, Message::RecentActivity { .. })
        )
    }

    async fn query(&mut self, data_dir: &Path, request: Message) -> Option<Message> {
        if let Some(reply) = self.query_connected(&request).await {
            return Some(reply);
        }
        // A restarted node can have a different port, token or version.
        self.conn = connect(data_dir).await.ok();
        let reply = self.exchange(&request).await;
        if reply
            .as_ref()
            .is_some_and(|reply| Self::expected(&request, reply))
        {
            return reply;
        }
        self.conn = None;
        // Only these audited older versions share the observation schema.
        // Do not infer compatibility from an arbitrary version/error or retry
        // after authentication refusal, malformed data or timeout.
        let protocol = [7, 8, 9, 10, 11, 12, 13, 14, 15, 16].into_iter().find(|version| {
            let rejection = format!(
                "this node speaks protocol {version}, the wrapper speaks protocol {PROTO_VERSION}: \
                 update crabfarm so that the node and the wrapper are the same version"
            );
            matches!(&reply, Some(Message::Error { message }) if *message == rejection)
        });
        let protocol = protocol.filter(|_| PROTO_VERSION == 17)?;
        self.conn = connect_version(data_dir, protocol).await.ok();
        self.query_connected(&request).await
    }
}

#[cfg(test)]
mod tests;
