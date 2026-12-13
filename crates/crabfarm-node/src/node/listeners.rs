//! Peer and local IPC admission, authentication and request dispatch.

use super::{
    CONTROL_SILENCE, FIRST_MESSAGE, InboundPermit, JOB_IDLE, MAX_IPC_UNAUTHENTICATED, Node, lock,
};
use crate::link::Link;
use crate::proto::{Message, NodeId};
use crate::transport::{self, Accepted, FramedConn};
use crate::{farm, ipc};
use anyhow::Context;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::Semaphore;

/// Close a local connection after its last frame so that frame arrives
/// (CF-39). Dropping a socket that still has unread input makes Windows send
/// a reset, and the peer may then lose the frame before reading it. So: end
/// the write side (FIN after the frame), then read and discard what the peer
/// already sent, for at most 1 s and 64 KiB, before the socket is dropped.
async fn close_after_error(mut tcp: tokio::net::TcpStream) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _ = tcp.shutdown().await;
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let mut buf = [0u8; 4096];
        let mut left = 64 * 1024usize;
        while left > 0 {
            match tcp.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => left = left.saturating_sub(n),
            }
        }
    })
    .await;
}

impl Node {
    pub(super) async fn peer_listener(self: Arc<Self>, listener: tokio::net::TcpListener) {
        loop {
            tokio::select! {
                _ = self.shutdown.cancelled() => return,
                acc = listener.accept() => {
                    let Ok((tcp, _)) = acc else { continue };
                    let Some(permit) = self.inbound.admit() else {
                        if let Some(suppressed) = self.inbound_refused_log.allow() {
                            tracing::info!(
                                suppressed,
                                "inbound connection refused: too many connections"
                            );
                        }
                        continue;
                    };
                    let node = self.clone();
                    self.tasks.spawn(async move {
                        if let Err(e) = node.handle_inbound(tcp, permit).await {
                            tracing::debug!("inbound connection: {e:#}");
                        }
                    });
                }
            }
        }
    }

    async fn handle_inbound(
        self: Arc<Self>,
        tcp: tokio::net::TcpStream,
        mut permit: InboundPermit,
    ) -> anyhow::Result<()> {
        match transport::accept(&self.tls, &self.id, tcp).await? {
            // The join keeps its unauthenticated slot until the reply is sent.
            Accepted::Join { request, mut conn } => {
                let reply = {
                    let mut invites = lock(&self.invites);
                    farm::handle_join(&self.id, &mut invites, &self.data_dir, &request)?
                };
                if matches!(reply, Message::JoinAccepted { .. }) {
                    tracing::info!("a new node joined the farm");
                }
                conn.send(&reply).await?;
                Ok(())
            }
            Accepted::Peer {
                node_id,
                hello,
                conn,
            } => {
                permit.unauthenticated = None;
                let mut link = Link::new_with_idle(conn, Some(JOB_IDLE));
                let first = tokio::time::timeout(FIRST_MESSAGE, link.recv())
                    .await
                    .context("peer sent nothing after Hello")?;
                match first {
                    Some(Message::RemoteQuery { id, cancel }) => {
                        let reply = self.build_query(node_id, id, cancel);
                        link.send_flushed(reply, Duration::from_secs(3)).await?;
                        link.close().await;
                        Ok(())
                    }
                    Some(Message::RemoteBuildProbe { profile }) => {
                        let compatible = matches!(hello, Message::Hello { proto: crate::proto::PROTO_VERSION, ref host_triple, .. } if host_triple == crabfarm_compiler::remote_workspace::TARGET);
                        let node = self.clone();
                        self.tasks
                            .cooperative(async move {
                                let _permit = permit;
                                node.serve_remote_build(link, profile, compatible, node_id)
                                    .await
                            })
                            .await?;
                        Ok(())
                    }
                    Some(m @ (Message::PeerList { .. } | Message::StatusUpdate(_))) => {
                        link.set_idle(Some(CONTROL_SILENCE));
                        self.run_control(node_id, hello, link, Some(m)).await;
                        Ok(())
                    }
                    Some(Message::Dialed { token }) => {
                        self.dialed_in(node_id, token, link);
                        Ok(())
                    }
                    Some(m) => self.serve_request(node_id, link, m).await,
                    None => Ok(()),
                }
            }
        }
    }

    /// Serve the request that opens a job or cache connection, whichever side
    /// opened it (inbound, or dialed back for the peer).
    pub(super) async fn serve_request(
        self: &Arc<Self>,
        peer: NodeId,
        link: Link,
        first: Message,
    ) -> anyhow::Result<()> {
        match first {
            Message::QueryMachineInfo => {
                link.send(Message::MachineInfo {
                    farm_host: self.id.ca_key_der.is_some(),
                })
                .await?;
                link.close().await;
                Ok(())
            }
            Message::RequestPeerTest => {
                self.respond_machine_test(link, peer, false).await;
                Ok(())
            }
            Message::Reserve { job_id } => {
                self.serve_job(peer, link, job_id).await;
                Ok(())
            }
            Message::CacheFetch { key, cache_paths } => {
                self.serve_cache(link, key, cache_paths).await;
                Ok(())
            }
            _ => anyhow::bail!("unexpected first message from a peer"),
        }
    }

    pub(super) async fn ipc_listener(
        self: Arc<Self>,
        listener: tokio::net::TcpListener,
        token: [u8; 32],
    ) {
        // Any local process can connect to the loopback port: at most
        // `MAX_IPC_UNAUTHENTICATED` connections may wait for their `IpcAuth`
        // (each for 2 s at most); the rest are dropped at accept (CF-19).
        let waiting = Arc::new(Semaphore::new(MAX_IPC_UNAUTHENTICATED));
        loop {
            tokio::select! {
                _ = self.shutdown.cancelled() => return,
                acc = listener.accept() => {
                    let Ok((tcp, _)) = acc else { continue };
                    let Ok(auth_slot) = waiting.clone().try_acquire_owned() else {
                        if let Some(suppressed) = self.ipc_refused_log.allow() {
                            tracing::warn!(
                                suppressed,
                                "IPC connection refused: too many waiting for authentication"
                            );
                        }
                        continue;
                    };
                    tcp.set_nodelay(true).ok();
                    let node = self.clone();
                    self.tasks.spawn(async move {
                        let mut conn = FramedConn::new(tcp);
                        let auth = ipc::authenticate(&mut conn, &token).await;
                        // The slot is for the wait, not for the life of the connection.
                        drop(auth_slot);
                        match auth {
                            ipc::Auth::Accepted => {}
                            ipc::Auth::Refused => {
                                tracing::debug!("IPC connection failed authentication");
                                return;
                            }
                            ipc::Auth::OtherVersion(theirs) => {
                                // Said once per node start: every crate of a
                                // build would repeat it. The wrapper is told
                                // each time and builds the crate itself.
                                static SAID: std::sync::atomic::AtomicBool =
                                    std::sync::atomic::AtomicBool::new(false);
                                let message = ipc::version_error(theirs);
                                if !SAID.swap(true, Ordering::Relaxed) {
                                    tracing::warn!("wrapper refused: {message}");
                                }
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(1),
                                    conn.send(&Message::Error { message }),
                                )
                                .await;
                                close_after_error(conn.stream).await;
                                return;
                            }
                        }
                        node.handle_ipc(Link::new(conn)).await;
                    });
                }
            }
        }
    }
}
