use super::super::dialogs::{heading, note};
use super::super::{Action, Badge, Block, Dashboard, MachineRole, Tab};
use super::farm_map::FarmMachine;
use super::pages::buttons;
use crabfarm::proto::{MachineTestOutcome as Outcome, NodeId};

impl Dashboard {
    pub(in crate::dashboard) fn compose_machines(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let Some(snapshot) = &s.snapshot else {
            note(
                b,
                "Machine status unavailable. Check Cargo routing or reopen this app.",
            );
            return;
        };
        heading(b, "Farm map");
        let local_role = if !snapshot.in_farm {
            MachineRole::NoFarm
        } else if snapshot.can_invite {
            MachineRole::Owner
        } else {
            MachineRole::Member
        };
        let mut machines = vec![FarmMachine {
            name: snapshot
                .local
                .as_ref()
                .map_or(snapshot.settings.node_name.clone(), |l| l.node_name.clone()),
            role: local_role,
            local: true,
            connection: if snapshot.local.is_some() {
                "Connected"
            } else if snapshot.running {
                "Node status unavailable"
            } else {
                "Node stopped"
            },
        }];
        machines.extend(snapshot.peers.iter().map(|(info, status)| FarmMachine {
            name: info.node_name.clone(),
            role: peer_role(snapshot.peer_farm_host(info.node_id)),
            local: false,
            connection: if status.is_none() {
                "Offline"
            } else if snapshot.peer(info, status.as_ref()).failing {
                "Job connections failing"
            } else {
                "Connected"
            },
        }));
        b.push(Block::FarmMap(machines));
        note(
            b,
            "Any connected node can share builds. The farm owner also manages invitations.",
        );
        buttons(
            b,
            vec![(
                "Invite machines",
                Action::Invite,
                !s.busy && snapshot.can_invite,
            )],
        );
        let local = snapshot.local.as_ref();
        let name = local.map_or(snapshot.settings.node_name.as_str(), |l| {
            l.node_name.as_str()
        });
        heading(
            b,
            if name.is_empty() {
                "This machine"
            } else {
                name
            },
        );
        let mut badges = vec![Badge::Neutral("This machine"), Badge::Farm(local_role)];
        badges.push(Badge::Neutral(if local.is_some() {
            "Connected"
        } else if snapshot.running {
            "Node status unavailable"
        } else {
            "Node stopped"
        }));
        b.push(Block::Badges(badges));
        if let Some(local) = local {
            note(
                b,
                format!(
                    "{}\nServing peers: {} / {} slots busy · Local compiles: {} / {}\nDelegated jobs: {} · Queued locally: {}",
                    local.host_triple,
                    local.slots_busy,
                    local.slots_total,
                    s.counter("running_local"),
                    snapshot.local_slots().unwrap_or(0),
                    s.counter("running_remote"),
                    local.queue_len
                ),
            );
            note(
                b,
                if local.accepting {
                    "Accepting work from peers"
                } else {
                    "Remote work paused"
                },
            );
        }
        if snapshot.can_invite {
            note(
                b,
                "Issues invitations and runs builds as a peer. Other nodes can build without a central scheduler.",
            );
        }
        if !snapshot.peers.is_empty() {
            note(
                b,
                "Test a tiny Rust compile in either direction below. Tests use an available serving slot, require the destination to have the source's Rust compiler build and host target installed, and may take up to 90 seconds.",
            );
        }
        for (info, status) in &snapshot.peers {
            heading(b, &info.node_name);
            let role = peer_role(snapshot.peer_farm_host(info.node_id));
            let connection = match status {
                None => "Offline",
                Some(status) if snapshot.peer(info, Some(status)).failing => {
                    "Job connections failing"
                }
                Some(_) => "Connected",
            };
            b.push(Block::Badges(vec![
                Badge::Farm(role),
                Badge::Neutral(connection),
            ]));
            if let Some(status) = status {
                let peer = snapshot.peer(info, Some(status));
                note(
                    b,
                    format!(
                        "{}\nServing peers: {} / {} slots busy · Queued locally: {}\n{}",
                        status.host_triple,
                        status.slots_busy,
                        status.slots_total,
                        status.queue_len,
                        if status.accepting {
                            "Accepting work from peers"
                        } else {
                            "Remote work paused"
                        }
                    ),
                );
                let supported = snapshot.supports_machine_tests();
                let reverse_supported = snapshot.peer_farm_host(info.node_id).is_some();
                let reverse_compatible =
                    local.is_some_and(|l| status.compiler_for_host_target_on(l).is_some());
                let expanded = self.expanded.contains(&info.node_id);
                buttons(
                    b,
                    vec![
                        (
                            "Test this → remote",
                            Action::MachineTest(info.node_id, false),
                            !s.busy
                                && supported
                                && peer.diagnostic_host_supported
                                && peer.accepting,
                        ),
                        (
                            "Test remote → this",
                            Action::MachineTest(info.node_id, true),
                            !s.busy
                                && supported
                                && reverse_supported
                                && reverse_compatible
                                && local.is_some_and(|l| l.accepting),
                        ),
                        (
                            if expanded {
                                "Hide details"
                            } else {
                                "Connection & toolchains"
                            },
                            Action::PeerDetails(info.node_id),
                            true,
                        ),
                    ],
                );
                if expanded {
                    note(
                        b,
                        format!(
                            "Node ID: {}\nAddresses: {}\nJob connection: {:?}",
                            info.node_id.to_hex(),
                            if info.addrs.is_empty() {
                                "Not advertised".into()
                            } else {
                                info.addrs.join(", ")
                            },
                            crabfarm::node::Reach::from_code(
                                snapshot.counter(&format!("reach.{}", info.node_id.to_hex()))
                            )
                        ),
                    );
                    for (i, tc) in status.toolchains.iter().enumerate() {
                        note(
                            b,
                            format!(
                                "Rust {} · {}",
                                tc.release,
                                tc.commit_hash.chars().take(12).collect::<String>()
                            ),
                        );
                        if let Some(targets) = status.targets.get(i) {
                            note(b, targets.join("\n"));
                        }
                    }
                    if status.toolchains.is_empty() {
                        note(b, "No toolchains reported.");
                    }
                }
                if !supported || !reverse_supported {
                    note(
                        b,
                        "Update the UI and both nodes to enable all machine tests.",
                    );
                }
                if supported
                    && !peer.diagnostic_host_supported
                    && let Some(local) = local
                {
                    note(
                        b,
                        format!(
                            "This machine → {}: needs a matching Rust compiler with {} installed on the destination.",
                            info.node_name, local.host_triple
                        ),
                    );
                }
                if supported && reverse_supported && !reverse_compatible {
                    note(
                        b,
                        format!(
                            "{} → this machine: needs a matching Rust compiler with {} installed here.",
                            info.node_name, status.host_triple
                        ),
                    );
                }
            } else {
                note(
                    b,
                    format!(
                        "Last seen {} UTC · Start this node to test jobs.",
                        super::pages::utc(info.last_seen)
                    ),
                );
            }
            self.compose_machine_results(b, info.node_id, &info.node_name);
        }
        if snapshot.peers.is_empty() {
            note(
                b,
                "No remote machines yet. Invite a trusted machine to add capacity.",
            );
        }
        if snapshot.in_farm {
            heading(b, "Farm membership");
            buttons(b, vec![("Join another farm…", Action::JoinFarm, !s.busy)]);
            note(
                b,
                "The node must be stopped first. The old identity is backed up under left-farms.",
            );
        }
        buttons(
            b,
            vec![("View job activity", Action::Tab(Tab::Activity), true)],
        );
    }

    fn compose_machine_results(&self, b: &mut Vec<Block>, peer: NodeId, name: &str) {
        for reverse in [false, true] {
            let direction = if reverse {
                format!("{name} → this machine")
            } else {
                format!("This machine → {name}")
            };
            if self.state.testing_machine == Some((peer, reverse)) {
                note(b, format!("{direction} · Compiling remotely…"));
            } else if let Some((outcome, ms)) = self.state.machine_tests.get(&(peer, reverse)) {
                let result = match outcome {
                    Outcome::Passed => "Passed · remote compile and returned metadata verified",
                    Outcome::Offline => "Unavailable · source cannot see the destination online",
                    Outcome::Incompatible => {
                        "Unavailable · update the nodes to test different hosts"
                    }
                    Outcome::NoToolchain => {
                        "Unavailable · install the same Rust compiler build and the source host target on the destination"
                    }
                    Outcome::NotAccepting => "Unavailable · destination is not accepting work",
                    Outcome::BusyOrUnreachable => {
                        "Could not start · destination busy, unreachable, or another test is running"
                    }
                    Outcome::Failed => {
                        "Failed · remote compilation or output verification failed; check Cargo routing diagnostics"
                    }
                    Outcome::TimedOut => "Timed out · retry or check the connection",
                    Outcome::Unsupported => {
                        "Unavailable · update the UI and both nodes, then retry"
                    }
                };
                note(
                    b,
                    format!(
                        "Last test: {direction}\n{result} · {:.1} s",
                        *ms as f64 / 1000.
                    ),
                );
            }
        }
    }
}

fn peer_role(host: Option<bool>) -> MachineRole {
    match host {
        Some(true) => MachineRole::Owner,
        Some(false) => MachineRole::Member,
        None => MachineRole::Unknown,
    }
}
