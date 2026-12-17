//! Machine inventory, capacity and direction-specific compile diagnostics.
use super::super::dialogs::{heading, note};
use super::super::{Action, Badge, Block, Dashboard, MachineRole, SettingsSection, Tab};
use super::farm_map::FarmMachine;
use super::pages::buttons;
use crate::backend::Snapshot;
use crabfarm::proto::{MachineTestOutcome as Outcome, PeerInfo, Status};

mod widgets;
pub(in crate::dashboard) use widgets::{metrics, test, tone_color};

#[derive(Clone, Copy)]
pub(crate) enum Tone {
    Neutral,
    Success,
    Attention,
}

pub(crate) struct Metric {
    pub label: &'static str,
    pub value: String,
    pub detail: String,
    pub usage: Option<(u64, u64)>,
}

impl Metric {
    fn new(label: &'static str, value: impl ToString, detail: impl Into<String>) -> Self {
        Self {
            label,
            value: value.to_string(),
            detail: detail.into(),
            usage: None,
        }
    }
    fn capacity(label: &'static str, busy: u64, total: Option<u64>) -> Self {
        Self {
            label,
            value: total.map_or_else(|| format!("{busy} / —"), |n| format!("{busy} / {n}")),
            detail: "slots busy".into(),
            usage: total.map(|n| (busy, n)),
        }
    }
}

pub(crate) struct CompileTest {
    pub title: String,
    pub detail: String,
    pub result: Option<String>,
    pub tone: Tone,
    pub action: Action,
    pub enabled: bool,
    pub running: bool,
}

impl Dashboard {
    pub(in crate::dashboard) fn remote_build_blocker(
        &self,
        peer: crabfarm::proto::NodeId,
    ) -> Option<&'static str> {
        if !crabfarm::remote_build::supported_host() || !self.is_coordinator_peer(peer) {
            return Some(
                "Remote Build requires a Windows x64 MSVC client and a separate coordinator.",
            );
        }
        let status = self
            .state
            .snapshot
            .as_ref()?
            .peers
            .iter()
            .find(|(info, _)| info.node_id == peer)?
            .1
            .as_ref();
        match status {
            None => Some("Bring this machine online to test Remote Build."),
            Some(s) if s.host_triple != crabfarm::remote_build::CARGO_TOOLCHAIN.1 => {
                Some("Remote Build requires a Windows x64 MSVC coordinator.")
            }
            _ => None,
        }
    }

    pub(in crate::dashboard) fn compose_machines(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let Some(snapshot) = &s.snapshot else {
            heading(b, "Machine status unavailable");
            note(
                b,
                "Check your node and Cargo routing to restore the machine list.",
            );
            buttons(
                b,
                vec![(
                    "Check setup",
                    Action::SettingsSection(SettingsSection::MachineSetup),
                    true,
                )],
            );
            return;
        };
        let local = snapshot.local.as_ref();
        let local_role = if !snapshot.in_farm {
            MachineRole::NoFarm
        } else if snapshot.can_invite {
            MachineRole::Owner
        } else {
            MachineRole::Member
        };
        let overview = s.overview();
        let offline = snapshot
            .peers
            .iter()
            .filter(|(_, status)| status.is_none())
            .count();
        heading(b, "Farm at a glance");
        b.push(Block::MachineMetrics(vec![
            Metric::new(
                "Connected peers",
                overview.connected,
                format!("{} known remote machines", snapshot.peers.len()),
            ),
            Metric::new(
                "Available to you",
                if local.is_some() {
                    overview.slots.to_string()
                } else {
                    "—".into()
                },
                "compatible remote slots",
            ),
            Metric::new(
                "Serving your farm",
                local.map_or_else(|| "—".into(), |l| l.slots_busy.to_string()),
                "jobs on this machine",
            ),
            Metric::new("Offline peers", offline, "last known membership"),
        ]));
        let mut actions = vec![];
        if !snapshot.in_farm {
            actions.push(("Create / join farm…", Action::Setup, !s.busy));
        } else if snapshot.can_invite {
            actions.push(("Invite machine", Action::Invite, !s.busy));
        }
        actions.push((
            if self.farm_map {
                "Hide farm map"
            } else {
                "Show farm map"
            },
            Action::FarmMap,
            true,
        ));
        actions.push(("View job activity", Action::Tab(Tab::Activity), true));
        buttons(b, actions);
        if !snapshot.in_farm {
            note(
                b,
                "Create a farm for your machines, or join one with an invitation code.",
            );
        } else if !snapshot.running {
            note(b, "Start this node to discover peers and share builds.");
        } else if local.is_none() {
            note(
                b,
                "Waiting for this node's status. Remote capacity is unavailable until it responds.",
            );
        } else if !snapshot.can_invite {
            note(
                b,
                "To add a machine, ask the farm owner for an invitation code.",
            );
        }
        if self.farm_map {
            let mut machines = vec![FarmMachine {
                name: local.map_or_else(
                    || snapshot.settings.node_name.clone(),
                    |l| l.node_name.clone(),
                ),
                role: local_role,
                local: true,
                connection: local_connection(snapshot),
            }];
            machines.extend(snapshot.peers.iter().map(|(info, status)| FarmMachine {
                name: info.node_name.clone(),
                role: peer_role(snapshot.peer_farm_host(info.node_id)),
                local: false,
                connection: peer_connection(snapshot, info, status.as_ref()),
            }));
            b.push(Block::FarmMap(machines));
            note(
                b,
                "Connections are relative to this machine. Any peer can share builds; the owner also manages invitations.",
            );
        }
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
        let mut badges = vec![Badge::Local("This machine"), Badge::Farm(local_role)];
        badges.push(Badge::Status(
            local_connection(snapshot),
            if local.is_some() {
                Tone::Success
            } else {
                Tone::Neutral
            },
        ));
        if let Some(local) = local {
            badges.push(admission(local));
        }
        b.push(Block::Badges(badges));
        node_version(b, snapshot, None);
        if let Some(local) = local {
            note(b, &local.host_triple);
            b.push(Block::MachineMetrics(vec![
                Metric::capacity(
                    "Serving peers",
                    local.slots_busy.into(),
                    Some(local.slots_total.into()),
                ),
                Metric::capacity(
                    "Local compiles",
                    s.counter("running_local"),
                    snapshot.local_slots().map(u64::from),
                ),
                Metric::new(
                    "Delegated",
                    s.counter("running_remote"),
                    "jobs running remotely",
                ),
                Metric::new("Queued", local.queue_len, "jobs waiting here"),
            ]));
        } else {
            note(
                b,
                if snapshot.running {
                    "The node is running, but live capacity has not been reported."
                } else {
                    "Your node is stopped. Start it to accept work and use remote capacity."
                },
            );
        }
        buttons(
            b,
            vec![
                (
                    if snapshot.running {
                        "Manage node"
                    } else {
                        "Start node"
                    },
                    if snapshot.running {
                        Action::NodeControl
                    } else {
                        Action::Start
                    },
                    !s.busy && snapshot.in_farm,
                ),
                (
                    "Build settings",
                    Action::SettingsSection(SettingsSection::Builds),
                    true,
                ),
            ],
        );
        for (info, status) in &snapshot.peers {
            heading(b, &info.node_name);
            let mut badges = vec![
                Badge::Farm(peer_role(snapshot.peer_farm_host(info.node_id))),
                Badge::Status(
                    peer_connection(snapshot, info, status.as_ref()),
                    match status {
                        None => Tone::Neutral,
                        Some(status) if snapshot.peer(info, Some(status)).failing => {
                            Tone::Attention
                        }
                        Some(_) => Tone::Success,
                    },
                ),
            ];
            if let Some(status) = status {
                badges.push(admission(status));
            }
            b.push(Block::Badges(badges));
            node_version(b, snapshot, Some(info.node_id));
            if let Some(status) = status {
                note(b, &status.host_triple);
                b.push(Block::MachineMetrics(vec![
                    Metric::capacity(
                        "Serving peers",
                        status.slots_busy.into(),
                        Some(status.slots_total.into()),
                    ),
                    Metric::new("Queued", status.queue_len, "jobs waiting there"),
                    Metric::new(
                        "Rust compilers",
                        status.toolchains.len(),
                        "installed toolchains",
                    ),
                ]));
            } else {
                note(
                    b,
                    format!(
                        "Last seen {} UTC. Start the remote node to reconnect.",
                        super::pages::utc(info.last_seen)
                    ),
                );
            }
            let expanded = self.expanded.contains(&info.node_id);
            buttons(
                b,
                vec![(
                    if expanded {
                        "Hide connection details"
                    } else {
                        "Connection & toolchains"
                    },
                    Action::PeerDetails(info.node_id),
                    true,
                )],
            );
            if expanded {
                note(
                    b,
                    format!(
                        "Node ID: {}\nAddresses: {}",
                        info.node_id.to_hex(),
                        if info.addrs.is_empty() {
                            "Not advertised".into()
                        } else {
                            info.addrs.join("\n")
                        }
                    ),
                );
                if let Some(status) = status {
                    note(
                        b,
                        format!(
                            "Job connection: {:?}",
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
                } else {
                    note(
                        b,
                        "Start the remote node to refresh its connection and installed toolchains.",
                    );
                }
            }
            let blocked = self.remote_build_blocker(info.node_id);
            let running = s.testing_remote_build == Some(info.node_id);
            buttons(
                b,
                vec![(
                    if running {
                        "Testing Remote Build…"
                    } else {
                        "Test Remote Build"
                    },
                    Action::TestRemoteBuild(info.node_id),
                    !s.busy && blocked.is_none(),
                )],
            );
            note(
                b,
                blocked.unwrap_or(
                    "Builds a sample Cargo project on this machine. No repository files are sent.",
                ),
            );
            if running {
                note(b, "Waiting for the executable · up to 3 minutes");
            } else if let Some(result) = s.remote_build_tests.get(&info.node_id) {
                match result {
                    Ok(()) => b.push(Block::Badges(vec![Badge::Status(
                        "Remote Build passed",
                        Tone::Success,
                    )])),
                    Err(reason) => note(b, format!("Remote Build failed: {reason}")),
                }
            }
            // Keep both directions and their last outcomes visible, even after a disconnect.
            for reverse in [false, true] {
                let blocked = test_blocker(snapshot, info, status.as_ref(), reverse);
                let running = s.testing_machine == Some((info.node_id, reverse));
                let (result, tone) = if running {
                    (
                        Some("Compiling remotely… · up to 90 seconds".into()),
                        Tone::Neutral,
                    )
                } else if let Some((outcome, ms)) = s.machine_tests.get(&(info.node_id, reverse)) {
                    (
                        Some(format!(
                            "Last test: {} · {:.1} s",
                            outcome_label(outcome),
                            *ms as f64 / 1000.
                        )),
                        if *outcome == Outcome::Passed {
                            Tone::Success
                        } else {
                            Tone::Attention
                        },
                    )
                } else {
                    (None, Tone::Neutral)
                };
                b.push(Block::MachineTest(CompileTest {
                    title: if reverse {
                        format!("{} → this machine", info.node_name)
                    } else {
                        format!("This machine → {}", info.node_name)
                    },
                    detail: blocked.clone().unwrap_or_else(|| {
                        if s.busy {
                            "Wait for the current operation to finish.".into()
                        } else {
                            "Ready · verifies a real remote Rust compile.".into()
                        }
                    }),
                    result,
                    tone,
                    action: Action::MachineTest(info.node_id, reverse),
                    enabled: !s.busy && blocked.is_none(),
                    running,
                }));
            }
        }
        if snapshot.peers.is_empty() {
            heading(b, "Grow your farm");
            note(
                b,
                if snapshot.can_invite {
                    "Invite another machine you own to share its build capacity. Open crabfarm there and join with your invitation code."
                } else if snapshot.in_farm {
                    "No remote machines yet. Ask the farm owner for an invitation to add another machine you own."
                } else {
                    "Your machines will appear here after you create or join a farm."
                },
            );
        }
        if snapshot.in_farm {
            heading(b, "Farm membership");
            note(
                b,
                "Joining another farm requires stopping this node. Your old identity is backed up under left-farms.",
            );
            buttons(b, vec![("Join another farm…", Action::JoinFarm, !s.busy)]);
        }
    }
}

fn node_version(b: &mut Vec<Block>, snapshot: &Snapshot, peer: Option<crabfarm::proto::NodeId>) {
    note(
        b,
        crabfarm::status::node_version(&snapshot.counters, peer).map_or_else(
            || "crabfarm version unavailable".into(),
            |version| format!("crabfarm {version}"),
        ),
    );
}

fn local_connection(snapshot: &Snapshot) -> &'static str {
    if snapshot.local.is_some() {
        "Connected"
    } else if snapshot.running {
        "Node status unavailable"
    } else {
        "Node stopped"
    }
}

fn peer_connection(snapshot: &Snapshot, info: &PeerInfo, status: Option<&Status>) -> &'static str {
    match status {
        None => "Offline",
        Some(status) if snapshot.peer(info, Some(status)).failing => "Job connections failing",
        Some(_) => "Connected",
    }
}

fn admission(status: &Status) -> Badge {
    if status.accepting {
        Badge::Status("Accepting work", Tone::Success)
    } else {
        Badge::Status("Remote work paused", Tone::Neutral)
    }
}

fn peer_role(host: Option<bool>) -> MachineRole {
    match host {
        Some(true) => MachineRole::Owner,
        Some(false) => MachineRole::Member,
        None => MachineRole::Unknown,
    }
}

fn test_blocker(
    snapshot: &Snapshot,
    info: &PeerInfo,
    remote: Option<&Status>,
    reverse: bool,
) -> Option<String> {
    let Some(local) = snapshot.local.as_ref() else {
        return Some(
            if snapshot.running {
                "Wait for this node's status before testing."
            } else {
                "Start this node and wait for its status before testing."
            }
            .into(),
        );
    };
    let Some(remote) = remote else {
        return Some("Start the remote node to test this direction.".into());
    };
    if !snapshot.supports_machine_tests()
        || (reverse && snapshot.peer_farm_host(info.node_id).is_none())
    {
        return Some("Update the UI and both nodes to enable this test.".into());
    }
    let (source, destination) = if reverse {
        (remote, local)
    } else {
        (local, remote)
    };
    if !destination.accepting {
        return Some(
            if reverse {
                "Resume remote work on this machine in Build settings."
            } else {
                "Resume remote work on the destination machine."
            }
            .into(),
        );
    }
    let compatible = if reverse {
        source.compiler_for_host_target_on(destination).is_some()
    } else {
        snapshot.peer(info, Some(remote)).diagnostic_host_supported
    };
    if !compatible {
        return Some(format!(
            "Install the same Rust compiler build and {} on the destination.",
            source.host_triple
        ));
    }
    None
}

fn outcome_label(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Passed => "Passed · remote compile and returned metadata verified",
        Outcome::Offline => "Unavailable · source cannot see the destination online",
        Outcome::Incompatible => "Unavailable · update the nodes to test different hosts",
        Outcome::NoToolchain => {
            "Unavailable · install the same Rust compiler build and the source host target on the destination"
        }
        Outcome::NotAccepting => "Unavailable · destination is not accepting work",
        Outcome::BusyOrUnreachable => {
            "Could not start · destination busy, unreachable, or another test is running"
        }
        Outcome::Failed => {
            "Failed · remote compilation or verification failed; check Cargo routing diagnostics"
        }
        Outcome::TimedOut => "Timed out · retry or check the connection",
        Outcome::Unsupported => "Unavailable · update the UI and both nodes, then retry",
    }
}

#[cfg(test)]
mod tests;
