//! Connection, coordinator selection and admission for Remote Build.

use super::CargoProfile;
use crate::{config::RemoteWorkspace, discovery, farm, proto::*, transport};
use anyhow::{Context, Result, bail, ensure};
use crabfarm_compiler::remote_workspace as ws;
use std::{path::Path, time::Duration};

pub(super) fn environment_matches(pin: Option<&str>, environment: BlobHash) -> bool {
    pin.is_none_or(|pin| pin == environment.to_hex())
}

pub(super) async fn select_coordinator(
    home: &Path,
    policy: &RemoteWorkspace,
    profile: CargoProfile,
    worktree: BlobHash,
) -> Result<(transport::FramedConn<transport::ClientStream>, BlobHash)> {
    ensure!(
        (1..=8).contains(&policy.coordinators.len()),
        "--peer auto requires 1 to 8 approved coordinators in remote_workspaces"
    );
    let mut chosen = None;
    for peer in &policy.coordinators {
        let probe = async {
            let mut conn = connect(home, peer).await?;
            let environment = negotiate(&mut conn, profile, false).await?;
            ensure!(
                environment_matches(policy.environment.as_deref(), environment),
                "environment mismatch"
            );
            conn.send(&Message::RemoteAffinity {
                worktree,
                registry: policy.registry,
            })
            .await?;
            let Some(Message::RemoteAffinityReply { warm }) = conn.recv_max(4096).await? else {
                bail!(
                    "coordinator does not support automatic selection or requested registry policy"
                );
            };
            Ok::<_, anyhow::Error>((conn, environment, warm))
        };
        match tokio::time::timeout(Duration::from_secs(10), probe).await {
            Ok(Ok((conn, environment, warm))) => {
                if warm || chosen.is_none() {
                    chosen = Some((peer, conn, environment, warm));
                }
                if warm || !policy.retain {
                    break;
                }
            }
            Ok(Err(e)) => eprintln!("Remote Build: skipping {}: {e}", log_safe(peer)),
            Err(_) => eprintln!("Remote Build: {} timed out", log_safe(peer)),
        }
    }
    let (peer, conn, environment, warm) =
        chosen.context("no compatible approved coordinator available")?;
    eprintln!("Remote Build: selected {} (warm={warm})", log_safe(peer));
    Ok((conn, environment))
}

pub(super) async fn connect_with_deadline(
    home: &Path,
    peer: &str,
) -> Result<transport::FramedConn<transport::ClientStream>> {
    tokio::time::timeout(Duration::from_secs(30), connect(home, peer))
        .await
        .context("coordinator connection timed out")?
}

pub(super) async fn negotiate(
    conn: &mut transport::FramedConn<transport::ClientStream>,
    profile: CargoProfile,
    report_progress: bool,
) -> Result<BlobHash> {
    let profile = profile.wire();
    if report_progress {
        eprintln!("Remote Build: waiting for coordinator (admission; up to 120s)");
    }
    let ready = tokio::time::timeout(Duration::from_secs(120), async {
        conn.send(&Message::RemoteBuildProbe { profile }).await?;
        conn.recv_max(4096).await
    })
    .await
    .context("coordinator did not admit build before deadline")??;
    match ready {
        Some(Message::RemoteBuildReady {
            profile: accepted,
            environment,
        }) if profile == accepted => Ok(environment),
        Some(Message::Error { message }) => bail!("coordinator refused: {}", log_safe(&message)),
        Some(_) => {
            bail!("peer does not support Remote Build profile {profile}; update the coordinator")
        }
        None => bail!("peer closed or rejected Remote Build negotiation; update the coordinator"),
    }
}

pub(super) async fn connect(
    home: &Path,
    peer: &str,
) -> Result<transport::FramedConn<transport::ClientStream>> {
    let id = farm::load(home)?.context("join the coordinator's farm first")?;
    let book = discovery::PeerBook::load(home)?;
    let mut matches = book
        .peers
        .iter()
        .filter(|p| p.node_name == peer || p.node_id.to_hex() == peer);
    let selected = matches
        .next()
        .context("unknown coordinator; check crabfarm status and peer name")?;
    ensure!(
        matches.next().is_none(),
        "ambiguous coordinator name; use its full node ID"
    );
    ensure!(
        selected.node_id != id.node_id,
        "cannot select this machine as coordinator"
    );
    let mut tls = transport::TlsContext::new(&id)?;
    tls.host_triple = ws::TARGET.into();
    for addr in selected.addrs.iter().take(16) {
        if !discovery::gossip_addr_ok(addr, true) {
            continue;
        }
        if let Ok((
            cert_id,
            Message::Hello {
                proto, host_triple, ..
            },
            conn,
        )) = transport::connect(&tls, &id, addr).await
        {
            ensure!(
                cert_id == selected.node_id,
                "coordinator certificate identity mismatch"
            );
            let cert = conn
                .stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|v| v.first())
                .context("missing coordinator certificate")?;
            ensure!(
                peer == cert_id.to_hex() || peer == farm::node_name_from_cert(cert)?,
                "coordinator certificate name mismatch"
            );
            ensure!(
                proto == PROTO_VERSION && host_triple == ws::TARGET,
                "incompatible coordinator; update the node and install Windows x64 MSVC toolchain"
            );
            return Ok(conn);
        }
    }
    bail!("coordinator unavailable; check that its node is online and directly reachable")
}
