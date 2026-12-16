//! Cargo routing, project setup and diagnostic metadata.

use super::super::dialogs::{heading, note};
use super::super::{
    Action, Badge, Block, CoordinatorPeer, Dashboard, Input, RepositoryAction, RepositoryFilter,
};
use super::machines::Tone;
use super::pages::{buttons, display_path};
use crate::state::Confirmation;
use crabfarm::{
    proto::{self, NodeId},
    remote_build::{self, Approval, CargoProfile, CoordinatorCheck},
};
use std::path::PathBuf;

impl std::fmt::Display for CoordinatorPeer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

fn route_label(enabled: bool, coordinator: Option<&str>) -> &'static str {
    if coordinator.is_some() {
        "Remote Build"
    } else if enabled {
        "Wrapper routing"
    } else {
        "Not routed"
    }
}

impl Dashboard {
    pub(in crate::dashboard) fn coordinator_peers(&self) -> Vec<CoordinatorPeer> {
        let Some(snapshot) = &self.state.snapshot else {
            return vec![];
        };
        let mut peers: Vec<_> = snapshot
            .peers
            .iter()
            .filter(|(peer, _)| {
                snapshot
                    .local
                    .as_ref()
                    .is_none_or(|local| local.node_id != peer.node_id)
            })
            .map(|(peer, status)| {
                let state = if status.is_some() {
                    "online"
                } else {
                    "offline"
                };
                CoordinatorPeer {
                    id: peer.node_id,
                    label: format!(
                        "{} · {state} ({})",
                        proto::log_safe(&peer.node_name),
                        peer.node_id.to_hex()
                    ),
                }
            })
            .collect();
        peers.sort_by(|a, b| a.label.cmp(&b.label));
        peers
    }

    pub(in crate::dashboard) fn coordinator_target(
        &self,
    ) -> Option<(PathBuf, NodeId, CargoProfile)> {
        let route = self.state.routing.as_ref()?;
        let peer = self.state.coordinator?;
        (remote_build::supported_host()
            && route.common_dir.is_some()
            && self.is_coordinator_peer(peer))
        .then_some((self.selected_repository()?, peer, route.approval.profile()?))
    }

    pub(in crate::dashboard) fn is_coordinator_peer(&self, id: NodeId) -> bool {
        self.state.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot
                .local
                .as_ref()
                .is_none_or(|local| local.node_id != id)
                && snapshot.peers.iter().any(|(peer, _)| peer.node_id == id)
        })
    }

    fn coordinator_name(&self, saved: &str) -> String {
        self.coordinator_peers()
            .into_iter()
            .find(|peer| peer.id.to_hex() == saved)
            .map_or_else(|| proto::log_safe(saved), |peer| peer.label)
    }

    pub(in crate::dashboard) fn compose_projects(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
        heading(b, "Repository Cargo dispatch");
        note(
            b,
            "A repository route controls what ordinary Cargo does when it reaches the dispatcher. Build placement settings only schedule eligible wrapper jobs; they do not choose a Remote Build coordinator.",
        );
        heading(b, "Choose a repository");
        b.push(Block::Input(Input::Project, "Repository or worktree path"));
        buttons(
            b,
            vec![
                ("Choose folder…", Action::Browse, enabled),
                (
                    "Check & remember",
                    Action::Diagnostics,
                    enabled && self.selected_repository().is_some(),
                ),
            ],
        );
        note(
            b,
            "Choose a trusted Git folder or paste its path. Checking saves it here without changing project files.",
        );
        if self.selected_repository().is_some() {
            buttons(b, vec![("Set up & repair", Action::Maintenance, enabled)]);
            note(
                b,
                "Repair enables this repository and all its worktrees and installs a missing dispatcher, updating user PATH on Windows. Only repair trusted folders.",
            );
            if self.checked_row.is_none() {
                self.compose_check_results(b, true);
            }
            match &s.routing {
                Some(route) if route.common_dir.is_some() => {
                    note(
                        b,
                        format!(
                            "Saved route: {}",
                            route_label(route.registered, route.coordinator.as_deref())
                        ),
                    );
                    if route.registered {
                        note(
                            b,
                            "Repository route enabled · This repository and all its worktrees use the saved Cargo route.",
                        );
                        if let Some(Block::Text { success, .. }) = b.last_mut() {
                            *success = true;
                        }
                    } else {
                        note(
                            b,
                            "This repository is not covered by Crabfarm routing. Enable it to route eligible builds to your farm.",
                        );
                    }
                    buttons(
                        b,
                        vec![(
                            if s.enabling_routing {
                                "Enabling repository…"
                            } else if route.coordinator.is_some() && route.registered {
                                "Disable Remote Build."
                            } else if route.registered {
                                "Disable repository…"
                            } else {
                                "Enable repository…"
                            },
                            Action::RouteEnable(!route.registered),
                            enabled,
                        )],
                    );
                    if route.coordinator.is_some() {
                        buttons(
                            b,
                            vec![("Use wrapper routing", Action::RouteEnable(true), enabled)],
                        );
                    }
                    if !route.installed || !route.on_path || route.bypassed || !route.remote_capable
                    {
                        note(b, route.summary());
                        note(
                            b,
                            "Repository registration is saved separately from dispatcher readiness. Use Set up & repair to repair setup; registration does not override a routing bypass.",
                        );
                    }
                    heading(b, "Remote Build");
                    if let Some(peer) = &route.coordinator {
                        note(
                            b,
                            format!("Saved coordinator: {}", self.coordinator_name(peer)),
                        );
                    }
                    if !route.remote_capable {
                        note(
                            b,
                            "Install or refresh the dispatcher in Set up & repair before enabling Remote Build.",
                        );
                    }
                    self.compose_remote_build(b, route);
                }
                Some(_) => note(
                    b,
                    "Could not identify the Git repository. Choose an available Git repository or worktree.",
                ),
                None => note(
                    b,
                    if s.routing_loading() {
                        "Checking selected repository routing…"
                    } else {
                        "Repository status unavailable. Use Check & remember to retry."
                    },
                ),
            }
        }
        self.compose_inventory(b);
    }

    fn compose_remote_build(&self, b: &mut Vec<Block>, route: &crabfarm::route::Status) {
        note(
            b,
            "One coordinator handles whole Cargo builds for this Git repository and all current and future worktrees on this machine. Each worktree still needs its own approved workspace and explicit file list.",
        );
        note(
            b,
            "Supports cargo build (b), check (c), test (t) and clippy with --release (-r), --bin NAME or --message-format=json. Informational commands and clean stay local. Unsupported invocations and coordinator failures fail without local fallback.",
        );
        note(b, match route.approval {
            Approval::Approved(profile) => format!("Selected worktree: approved in config.toml ({})", profile.label()),
            Approval::NotApproved => "Selected worktree: not approved. Add a [[remote_workspaces]] entry with its root and explicit files to this machine’s config.toml before building.".into(),
            Approval::Unavailable => "Selected worktree: could not verify approval. Check the path, protected paths and workspace settings in config.toml.".into(),
        });
        let (release, triple) = remote_build::CARGO_TOOLCHAIN;
        note(
            b,
            format!("Requires Windows x64 MSVC and coordinator Rust {release} ({triple})."),
        );
        if !remote_build::supported_host() {
            note(b, "Remote Build is not supported from this machine.");
            return;
        }
        let peers = self.coordinator_peers();
        if peers.is_empty() {
            note(
                b,
                "No known farm peers. Join the farm or let the node discover the coordinator, then refresh.",
            );
            return;
        }
        b.push(Block::CoordinatorPicker(peers));
        note(
            b,
            "The check sends no workspace files and does not save the route or reserve later capacity. Applying changes the route for all worktrees; it does not approve any of them.",
        );
        let target = self.coordinator_target();
        let check = self
            .state
            .coordinator_check
            .as_ref()
            .filter(|(checked, _)| self.state.coordinator == Some(*checked))
            .map(|(_, result)| result);
        if let Some(result) = check {
            note(b, match result {
                CoordinatorCheck::Ready(profile) => format!("Coordinator available at check time: verified {} and Rust {release} ({triple}).", profile.label()),
                CoordinatorCheck::Unreachable => "Could not connect to the coordinator. Check that its node is online, directly reachable, and running a compatible version.".into(),
                CoordinatorCheck::NotReady(profile, reason) => format!(
                    "Coordinator did not accept {}. {reason}",
                    profile.label()
                ),
                CoordinatorCheck::EnvironmentMismatch => "Coordinator installation does not match this worktree’s approved environment fingerprint.".into(),
                CoordinatorCheck::WorkspaceUnavailable => "Could not verify the selected worktree’s approval settings. Check config.toml and refresh.".into(),
                CoordinatorCheck::UnsupportedHost => "Remote Build is not supported from this machine.".into(),
            });
        }
        let enabled = !self.state.busy;
        buttons(
            b,
            vec![
                (
                    "Check coordinator",
                    Action::CheckCoordinator,
                    enabled && target.is_some(),
                ),
                (
                    "Apply Remote Build route",
                    Action::RouteRemote,
                    enabled
                        && route.remote_capable
                        && target.is_some_and(|(_, _, profile)| {
                            check == Some(&CoordinatorCheck::Ready(profile))
                        }),
                ),
            ],
        );
    }

    fn compose_check_results(&self, b: &mut Vec<Block>, repository: bool) {
        use crabfarm::doctor::Level;
        let s = if repository {
            &self.state.repository_checks
        } else {
            &self.state.machine_checks
        };
        let progress = self.state.check_progress(repository);
        if progress.is_none() && !s.checked && s.maintenance_message.is_empty() {
            return;
        }
        let issues = s.issues();
        if let Some(message) = progress {
            note(b, message);
            return;
        }
        if repository && !s.maintenance_message.is_empty() {
            note(b, &s.maintenance_message);
        }
        if !s.checked {
            return;
        }
        note(
            b,
            format!(
                "Last checks: {} findings · {issues} need attention",
                s.findings.len()
            ),
        );
        let mut findings: Vec<_> = s
            .findings
            .iter()
            .filter(|f| self.diagnostic_details || f.level >= Level::Warn)
            .collect();
        findings.sort_by_key(|f| std::cmp::Reverse(f.level));
        for f in findings {
            let label = match f.level {
                Level::Problem => "Problem",
                Level::Warn => "Warning",
                Level::Note => "Note",
                Level::Ok => "OK",
            };
            note(b, format!("{label}: {}", f.text));
            if self.diagnostic_details
                && let Some(hint) = &f.hint
            {
                note(b, hint);
            }
        }
        if self.diagnostic_details && !repository {
            note(
                b,
                "Checks use this app's PATH. Terminal aliases and IDE Cargo paths may differ. Share a secret-free report with crabfarm doctor --dump. Startup controls are under Settings.",
            );
            if !cfg!(windows) {
                note(
                    b,
                    "Run crabfarm route install in your terminal to see the PATH line for your shell profile.",
                );
            }
        }
        buttons(
            b,
            vec![(
                if self.diagnostic_details {
                    "Hide details"
                } else {
                    "Show details"
                },
                Action::DiagnosticDetails,
                true,
            )],
        );
    }

    fn compose_inventory(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
        heading(b, "Saved repositories");
        let Some(snapshot) = &s.snapshot else {
            note(
                b,
                "Repository inventory is unavailable. Waiting for status.",
            );
            return;
        };
        let repositories = &snapshot.repositories;
        if repositories.is_empty() {
            note(
                b,
                "No repositories yet. Choose a folder above, then use Check & remember.",
            );
            return;
        }
        let total = repositories.len();
        let enabled_count = repositories.iter().filter(|r| r.enabled).count();
        let unavailable = repositories.iter().filter(|r| !r.available).count();
        note(
            b,
            format!("{total} remembered · {enabled_count} enabled · {unavailable} unavailable"),
        );
        buttons(
            b,
            vec![
                ("All", Action::RepositoryFilter(RepositoryFilter::All), true),
                (
                    "Enabled",
                    Action::RepositoryFilter(RepositoryFilter::Enabled),
                    true,
                ),
                (
                    "Disabled",
                    Action::RepositoryFilter(RepositoryFilter::Disabled),
                    true,
                ),
                (
                    "Unavailable",
                    Action::RepositoryFilter(RepositoryFilter::Unavailable),
                    true,
                ),
            ],
        );
        note(
            b,
            "Repair enables all worktrees and installs a missing dispatcher (updates Windows PATH). Only repair trusted folders. Tests may run locally; see Activity for routing.",
        );
        let start = b.len();
        // Filter after enumeration: confirmations and backend actions use snapshot indices.
        for (index, repository) in repositories.iter().enumerate() {
            if !match self.repository_filter {
                RepositoryFilter::All => true,
                RepositoryFilter::Enabled => repository.enabled,
                RepositoryFilter::Disabled => !repository.enabled,
                RepositoryFilter::Unavailable => !repository.available,
            } {
                continue;
            }
            let name = repository
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .unwrap_or("Repository");
            b.push(Block::RepositoryRow {
                index,
                expanded: self.expanded_repository.as_ref() == Some(&repository.path),
            });
            note(b, name);
            if let Some(Block::Text { size, .. }) = b.last_mut() {
                *size = super::super::style::SUBHEADING_SIZE;
            }

            let (label, tone) = if !repository.available {
                (
                    if repository.enabled {
                        "Unavailable · enabled"
                    } else {
                        "Unavailable · disabled"
                    },
                    Tone::Attention,
                )
            } else if repository.enabled {
                (
                    route_label(true, repository.coordinator.as_deref()),
                    Tone::Success,
                )
            } else {
                (route_label(false, None), Tone::Neutral)
            };
            b.push(Block::Badges(vec![Badge::Status(label, tone)]));
            if !repository.available {
                note(
                    b,
                    format!(
                        "Saved route: {}",
                        route_label(repository.enabled, repository.coordinator.as_deref())
                    ),
                );
            }
            if let Some(peer) = &repository.coordinator {
                note(
                    b,
                    format!("Saved coordinator: {}", self.coordinator_name(peer)),
                );
            }
            let readable = display_path(&repository.path);
            note(b, &readable);
            if !repository.available {
                note(
                    b,
                    "Path missing: choose an existing repository or worktree above to check again.",
                );
            } else if repository.coordinator.is_some() {
                note(
                    b,
                    "These compile tests are wrapper-only. Run ordinary cargo check from an approved workspace to verify Remote Build.",
                );
            } else if !repository.enabled {
                note(b, "Enable routing to run compile tests.");
            }
            buttons(
                b,
                vec![
                    (
                        if repository.enabled {
                            "Disable repository…"
                        } else {
                            "Enable repository…"
                        },
                        Action::Repository(
                            index,
                            RepositoryAction::RouteEnable(!repository.enabled),
                        ),
                        enabled && repository.available,
                    ),
                    (
                        "Check only",
                        Action::Repository(index, RepositoryAction::Diagnostics),
                        enabled && repository.available,
                    ),
                    (
                        "Set up & repair",
                        Action::Repository(index, RepositoryAction::Maintenance),
                        enabled && repository.available,
                    ),
                    (
                        "Test repository…",
                        Action::Confirm(Confirmation::RepositoryTest(index, false)),
                        enabled
                            && repository.available
                            && repository.enabled
                            && repository.coordinator.is_none(),
                    ),
                    (
                        "Test demo worktree…",
                        Action::Confirm(Confirmation::RepositoryTest(index, true)),
                        enabled
                            && repository.available
                            && repository.enabled
                            && repository.coordinator.is_none(),
                    ),
                ],
            );
            if self.checked_row.as_ref() == Some(&repository.path) {
                self.compose_check_results(b, true);
            }
            if let Some((_, message)) = s
                .repository_tests
                .iter()
                .find(|(path, _)| display_path(path) == readable)
            {
                note(b, format!("Latest compile test result: {message}"));
            }
        }
        if b.len() == start {
            note(
                b,
                "No repositories match this filter. Choose All to see every repository.",
            );
        }
    }

    pub(in crate::dashboard) fn compose_machine_setup(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
        let checks = &s.machine_checks;
        heading(
            b,
            if s.check_progress(false).is_some() {
                "Checks running"
            } else if !checks.checked {
                "Keep your setup ready"
            } else if checks.issues() > 0 {
                "Setup needs attention"
            } else {
                "Checks passed"
            },
        );
        note(
            b,
            "Check this machine without making changes. Maintenance also starts the farm node if needed and clears temporary connection delays.",
        );
        buttons(
            b,
            vec![
                ("Check machine", Action::CheckMachine, enabled),
                ("Run maintenance", Action::MaintainMachine, enabled),
            ],
        );
        if let Some(progress) = s.check_progress(false) {
            note(b, progress);
        } else if !checks.maintenance_message.is_empty() {
            note(b, &checks.maintenance_message);
        }
        if s.snapshot
            .as_ref()
            .is_some_and(|snapshot| !snapshot.in_farm)
        {
            note(b, "Create or join a farm to finish setup.");
            buttons(b, vec![("Create or join farm…", Action::Setup, enabled)]);
        }
        heading(b, "Cargo dispatcher");
        note(
            b,
            "Removing the dispatcher stops Cargo routing for every repository on this machine. Your registrations stay saved.",
        );
        buttons(
            b,
            vec![
                (
                    "Install dispatcher…",
                    Action::Confirm(Confirmation::RouteInstall(true)),
                    enabled,
                ),
                (
                    "Remove dispatcher…",
                    Action::Confirm(Confirmation::RouteInstall(false)),
                    enabled,
                ),
            ],
        );
        if !s.dispatcher_message.is_empty() {
            note(b, &s.dispatcher_message);
        }
        note(
            b,
            if cfg!(windows) {
                "Installation updates user PATH. Restart terminals and this app afterward."
            } else {
                "After installation, add the dispatcher to your shell PATH using the printed instructions."
            },
        );
        if checks.checked && s.check_progress(false).is_none() {
            heading(b, "Diagnostics");
            self.compose_check_results(b, false);
        }
    }
}
