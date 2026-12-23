//! Scriptable read-only observations and explicit machine diagnostics.

use super::cli::{ActivityArgs, Destination, MachinesCmd};
use anyhow::Context;
use crabfarm_management::{config, machine_tests, proto::*, remote_build, status};
use serde_json::json;

pub(super) fn status_json() -> anyhow::Result<i32> {
    let home = config::data_dir()?;
    let reply = status::query_status(&home).context("could not read node status")?;
    println!(
        "{}",
        json!({"local": reply.local, "peers": reply.peers, "counters": reply.counters})
    );
    Ok(0)
}

pub(super) fn activity(args: ActivityArgs) -> anyhow::Result<i32> {
    let home = config::data_dir()?;
    let mut jobs = status::query_activity(&home).context("could not read node activity")?;
    let search = args.search.map(|s| s.to_lowercase());
    jobs.retain(|job| {
        let destination = match job.destination {
            Some(JobDestination::Local) => Destination::Local,
            Some(JobDestination::Remote(_)) => Destination::Remote,
            Some(JobDestination::Serving(_)) => Destination::Serving,
            Some(JobDestination::Cache) => Destination::Cache,
            None => Destination::Unassigned,
        };
        args.destination.is_none_or(|d| d == destination)
            && (!args.active || matches!(job.state, JobState::Queued | JobState::Running))
            && search.as_ref().is_none_or(|s| {
                job.crate_name.to_lowercase().contains(s)
                    || job
                        .repo_name
                        .as_ref()
                        .is_some_and(|name| name.to_lowercase().contains(s))
            })
    });
    jobs.sort_by_key(|job| std::cmp::Reverse(job.started_unix_ms));
    jobs.truncate(args.limit);
    if args.json {
        println!("{}", serde_json::to_string(&jobs)?);
    } else if jobs.is_empty() {
        println!("No matching jobs.");
    } else {
        println!(
            "{:<16}  {:<12}  {:>10}  CRATE / REPOSITORY",
            "STATE", "ROUTE", "ELAPSED MS"
        );
        for job in jobs {
            let route = match job.destination {
                Some(JobDestination::Local) => "local".into(),
                Some(JobDestination::Remote(id)) => format!("remote:{}", id.to_hex()),
                Some(JobDestination::Serving(id)) => format!("serving:{}", id.to_hex()),
                Some(JobDestination::Cache) => "cache".into(),
                None => "-".into(),
            };
            let reason = job
                .local_reason
                .map_or(String::new(), |r| format!(" ({r:?})"));
            let repo = job
                .repo_name
                .map_or(String::new(), |r| format!(" / {}", clean(&r)));
            let state = format!("{:?}", job.state);
            println!(
                "{state:<16}  {route:<12}  {:>10}  {}{repo}{reason}",
                job.elapsed_ms,
                clean(&job.crate_name)
            );
        }
    }
    Ok(0)
}

pub(super) fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn select_peer(peers: &[(PeerInfo, Option<Status>)], selector: &str) -> anyhow::Result<NodeId> {
    if let Some((peer, _)) = peers
        .iter()
        .find(|(p, _)| p.node_id.to_hex().eq_ignore_ascii_case(selector))
    {
        return Ok(peer.node_id);
    }
    let mut matches = peers.iter().filter(|(p, _)| p.node_name == selector);
    let (peer, _) = matches
        .next()
        .context("unknown peer; run `crabfarm machines list`")?;
    anyhow::ensure!(
        matches.next().is_none(),
        "peer name is ambiguous; use its node ID from `crabfarm machines list`"
    );
    Ok(peer.node_id)
}

pub(super) fn machines(cmd: MachinesCmd) -> anyhow::Result<i32> {
    use MachinesCmd::*;
    let home = config::data_dir()?;
    let reply =
        status::query_status(&home).context("could not read the local node's machine list")?;
    match cmd {
        List { json } => {
            if json {
                let peers: Vec<_> = reply.peers.iter().map(|(p, s)| json!({
                    "id": p.node_id.to_hex(), "name": p.node_name, "status": s,
                    "last_seen": p.last_seen, "farm_host": status::farm_host(&reply.counters, Some(p.node_id)),
                })).collect();
                println!("{}", serde_json::to_string(&peers)?);
            } else if reply.peers.is_empty() {
                println!("No peers known to the local node.");
            } else {
                println!("{:<32}  {:<12}  NAME", "NODE ID", "STATE");
                for (p, s) in &reply.peers {
                    let state = match s {
                        Some(s) if s.accepting => "accepting",
                        Some(_) => "online",
                        None => "offline",
                    };
                    println!(
                        "{}  {state:<12}  {}",
                        p.node_id.to_hex(),
                        clean(&p.node_name)
                    );
                }
            }
        }
        Test { peer, reverse } => {
            let id = select_peer(&reply.peers, &peer)?;
            let (outcome, ms) =
                machine_tests::observe(&home, id, reverse).map_err(|error| match error {
                    machine_tests::ObservationError::Unavailable => anyhow::anyhow!(
                        "machine test unavailable; check the local node and its version"
                    ),
                    machine_tests::ObservationError::TimedOut => {
                        anyhow::anyhow!("machine test timed out")
                    }
                })?;
            println!("{outcome:?} ({ms} ms)");
            return Ok(i32::from(outcome != MachineTestOutcome::Passed));
        }
        TestRemoteBuild { peer } => {
            let id = select_peer(&reply.peers, &peer)?;
            remote_build::test_machine(&home, id).map_err(|e| anyhow::anyhow!("{}", clean(&e)))?;
            println!("Remote Build sample passed; no artifact was installed or executed.");
        }
        CheckCoordinator { peer, path } => {
            let id = select_peer(&reply.peers, &peer)?;
            use remote_build::CoordinatorCheck::*;
            match remote_build::check_coordinator(&home, &super::absolute(path)?, id) {
                Ready(profile) => println!(
                    "Coordinator ready for {}; no build slot reserved.",
                    profile.label()
                ),
                Unreachable => anyhow::bail!("coordinator unreachable"),
                NotReady(profile, reason) => anyhow::bail!(
                    "coordinator not ready for {}: {}",
                    profile.label(),
                    clean(&reason)
                ),
                EnvironmentMismatch => {
                    anyhow::bail!("coordinator does not match the pinned build environment")
                }
                WorkspaceUnavailable => anyhow::bail!("could not determine workspace approval"),
                UnsupportedHost => anyhow::bail!("Remote Build requires Windows x64 MSVC"),
            }
        }
    }
    Ok(0)
}
