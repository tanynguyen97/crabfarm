//! Fixed, directed compilation diagnostics through the normal job executor.
use super::{Node, lock};
use crate::cas::{self, Assembler, AssemblyBudget};
use crate::link::Link;
use crate::proto::{
    Arg, BlobHash, ClientPath, InputFile, JobId, JobSpec, MachineTestOutcome as Outcome, Message,
    NodeId, PathStyle, Status, ToolchainId,
};
use crate::submitter::Liveness;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TEST_TIMEOUT: Duration = Duration::from_secs(90);
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const ROLE_RETRY: Duration = Duration::from_secs(30);
const SOURCE: &[u8] = b"#![no_std]\npub const CRABFARM_MACHINE_TEST: u32 = 42;\n";
static OUTPUT_BUDGET: AssemblyBudget = AssemblyBudget::new(8, 8 * 1024 * 1024);

impl Node {
    pub(super) fn start_machine_role_discovery(self: &Arc<Self>, peer: NodeId) {
        let now = Instant::now();
        {
            let mut peers = lock(&self.peers);
            let Some(p) = peers.get_mut(&peer) else {
                return;
            };
            if p.conns == 0
                || p.farm_host.is_some()
                || p.farm_role_retry_at.is_some_and(|retry| retry > now)
            {
                return;
            }
            p.farm_role_retry_at = Some(now + ROLE_RETRY);
        }
        let node = self.clone();
        self.tasks.spawn(async move {
            node.discover_machine_role(peer).await;
        });
    }

    pub(super) async fn discover_machine_role(self: &Arc<Self>, peer: NodeId) {
        let deadline = tokio::time::Instant::now() + OPEN_TIMEOUT;
        let Some(mut link) = self.open_machine_info_link(peer, deadline).await else {
            return;
        };
        let role = tokio::time::timeout_at(deadline, async {
            link.send(Message::QueryMachineInfo).await.ok()?;
            match link.recv().await? {
                Message::MachineInfo { farm_host } => Some(farm_host),
                _ => None,
            }
        })
        .await
        .ok()
        .flatten();
        if let Some(role) = role
            && let Some(p) = lock(&self.peers).get_mut(&peer)
            && p.conns > 0
        {
            p.farm_host = Some(role);
        }
    }

    /// Optional metadata has its own retry limit; it must neither honor nor
    /// change the job path's five-minute direct-connection pause.
    async fn open_machine_info_link(
        self: &Arc<Self>,
        peer: NodeId,
        deadline: tokio::time::Instant,
    ) -> Option<Link> {
        let can_dial_back = !lock(&self.peers).get(&peer)?.ctrl.is_empty();
        let direct_deadline = if can_dial_back {
            let now = tokio::time::Instant::now();
            now + deadline.saturating_duration_since(now) / 2
        } else {
            deadline
        };
        if let Some(mut race) = self.connect_peer(peer, direct_deadline).await
            && let Some((_, conn)) = race.next().await
        {
            return Some(Link::new(conn));
        }
        if can_dial_back
            && let crate::submitter::DialBackOutcome::Connected(link) =
                self.dial_back_link(peer, deadline).await
        {
            return Some(link);
        }
        None
    }

    pub(crate) async fn respond_machine_test(
        self: &Arc<Self>,
        mut link: Link,
        peer: NodeId,
        reverse: bool,
    ) {
        let started = Instant::now();
        let outcome = if let Ok(_permit) = self.machine_test_sem.try_acquire() {
            tokio::select! {
                result = tokio::time::timeout(TEST_TIMEOUT, async {
                    if reverse { self.reverse_machine_test(peer).await }
                    else { self.test_machine_job(peer).await }
                }) => result.unwrap_or(Outcome::TimedOut),
                _ = link.recv() => return,
                _ = self.shutdown.cancelled() => return,
            }
        } else {
            Outcome::BusyOrUnreachable
        };
        let _ = link
            .send(Message::MachineTestResult {
                outcome,
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
            .await;
        link.close().await;
    }

    async fn reverse_machine_test(self: &Arc<Self>, peer: NodeId) -> Outcome {
        let Some(mut link) = self
            .open_conn(peer, tokio::time::Instant::now() + OPEN_TIMEOUT)
            .await
        else {
            return Outcome::BusyOrUnreachable;
        };
        if link.send(Message::RequestPeerTest).await.is_err() {
            return Outcome::Unsupported;
        }
        match link.recv().await {
            Some(Message::MachineTestResult { outcome, .. }) => outcome,
            _ => Outcome::Unsupported,
        }
    }

    async fn test_machine_job(self: &Arc<Self>, peer: NodeId) -> Outcome {
        let status = lock(&self.peers)
            .get(&peer)
            .filter(|p| p.conns > 0)
            .and_then(|p| p.status.clone());
        let Some(status) = status else {
            return Outcome::Offline;
        };
        let toolchain = match common_toolchain(&self.own_status(), &status) {
            Ok(tc) => tc,
            Err(outcome) => return outcome,
        };
        let spec = fixture_spec(toolchain);
        let live = Liveness::new();
        let Some(mut link) = self
            .open_job_link(
                peer,
                spec.job_id,
                &live,
                tokio::time::Instant::now() + OPEN_TIMEOUT,
            )
            .await
        else {
            return Outcome::BusyOrUnreachable;
        };
        let result = self.drive_machine_job(&mut link, &spec).await;
        // Closing the link also cancels/reaps the executor's recorded child.
        if result.is_err() {
            let _ = link.send(Message::Cancel).await;
        }
        link.close().await;
        result.unwrap_or(Outcome::Failed)
    }

    async fn drive_machine_job(&self, link: &mut Link, spec: &JobSpec) -> anyhow::Result<Outcome> {
        link.send(Message::JobRequest {
            spec: spec.clone(),
            blob_key: self.id.blob_key,
        })
        .await?;
        let expected = child_path(&spec.out_dir, "libcrabfarm_machine_test.rmeta");
        let hash = BlobHash::of(SOURCE);
        let mut started = false;
        let mut uploaded = false;
        let mut output: Option<(BlobHash, u64, Assembler)> = None;
        let mut verified = false;
        while let Some(frame) = link.recv().await {
            match frame {
                Message::NeedBlobs { hashes } if !uploaded && hashes == vec![hash] => {
                    uploaded = true;
                    for (offset, last, data) in cas::chunks(SOURCE) {
                        link.send(Message::BlobChunk {
                            hash,
                            offset,
                            last,
                            data,
                        })
                        .await?;
                    }
                }
                Message::Started if !started => started = true,
                Message::Output { path, hash, size }
                    if started
                        && output.is_none()
                        && !verified
                        && path == expected
                        && size > 0
                        && size <= 1024 * 1024 =>
                {
                    output = Some((hash, size, Assembler::with_budget(&OUTPUT_BUDGET)));
                }
                Message::BlobChunk {
                    hash,
                    offset,
                    last,
                    data,
                } => {
                    let (want, size, assembly) = output
                        .as_mut()
                        .ok_or_else(|| anyhow::anyhow!("unexpected output"))?;
                    anyhow::ensure!(hash == *want, "unexpected output hash");
                    if let Some(bytes) = assembly.push(&hash, offset, last, &data)? {
                        anyhow::ensure!(bytes.len() as u64 == *size, "unexpected output size");
                        verified = true;
                        output = None;
                    }
                }
                Message::Keepalive
                | Message::Timing { .. }
                | Message::Stderr { .. }
                | Message::Stdout { .. } => {}
                Message::Exit { code: 0 } if started && verified && output.is_none() => {
                    return Ok(Outcome::Passed);
                }
                _ => return Ok(Outcome::Failed),
            }
        }
        Ok(Outcome::Failed)
    }
}

fn common_toolchain(local: &Status, remote: &Status) -> Result<ToolchainId, Outcome> {
    if local.host_triple != remote.host_triple || !local.host_triple.contains("windows") {
        return Err(Outcome::Incompatible);
    }
    if !remote.accepting {
        return Err(Outcome::NotAccepting);
    }
    local
        .toolchains
        .iter()
        .enumerate()
        .find_map(|(i, tc)| {
            let local_target = local
                .targets
                .get(i)
                .is_some_and(|ts| ts.contains(&local.host_triple));
            (local_target
                && remote.toolchains.iter().enumerate().any(|(j, other)| {
                    tc.same_compiler(other)
                        && remote
                            .targets
                            .get(j)
                            .is_some_and(|ts| ts.contains(&local.host_triple))
                }))
            .then(|| tc.clone())
        })
        .ok_or(Outcome::NoToolchain)
}

fn fixture_spec(toolchain: ToolchainId) -> JobSpec {
    let job_id = JobId(rand::random());
    let root = format!("C:\\crabfarm-machine-test\\{}", NodeId(job_id.0).to_hex());
    let cwd = ClientPath::parse(PathStyle::Windows, &root).expect("fixture path");
    let input = child_path(&cwd, "lib.rs");
    let out_dir = child_path(&cwd, "out");
    let target = toolchain.host.clone();
    JobSpec {
        job_id,
        toolchain,
        target: target.clone(),
        args: vec![
            Arg::Plain("--crate-name=crabfarm_machine_test".into()),
            Arg::Plain("--crate-type=lib".into()),
            Arg::Plain("--edition=2021".into()),
            Arg::Plain("--emit=metadata".into()),
            Arg::Path(input.clone()),
            Arg::Plain("--out-dir".into()),
            Arg::Path(out_dir.clone()),
            Arg::Plain("--target".into()),
            Arg::Plain(target),
        ],
        cwd,
        env: vec![],
        extra_env: vec![],
        build_env: vec![],
        inputs: vec![InputFile {
            path: input,
            hash: BlobHash::of(SOURCE),
            size: SOURCE.len() as u64,
            executable: false,
        }],
        dirs: vec![out_dir.clone()],
        out_dir,
        crate_name: "crabfarm_machine_test".into(),
        no_retain: true,
        needs_host: true,
        cache_paths: Vec::new(),
        shared_cache: false,
    }
}

fn child_path(parent: &ClientPath, name: &str) -> ClientPath {
    ClientPath::parse(parent.style, &format!("{}\\{name}", parent.path)).expect("fixture path")
}

#[cfg(test)]
mod tests;
