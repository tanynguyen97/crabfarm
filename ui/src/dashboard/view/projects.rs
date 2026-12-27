//! Cargo routing, project setup and diagnostic metadata.

use super::super::dialogs::{heading, note};
use super::super::{Action, Badge, Block, Dashboard, Input, RepositoryAction, RepositoryFilter};
use super::machines::Tone;
use super::pages::{buttons, display_path};
use crate::state::Confirmation;

const ROUTING_UNAVAILABLE: &str = "Wrapper routing unavailable";

fn route_label(enabled: bool, blocked: bool) -> &'static str {
    if blocked {
        ROUTING_UNAVAILABLE
    } else if enabled {
        "Wrapper routing"
    } else {
        "Not routed"
    }
}

impl Dashboard {
    pub(in crate::dashboard) fn compose_projects(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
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
        if self.selected_repository().is_none() {
            note(
                b,
                "Choose a trusted Git folder or select a saved repository below.",
            );
        } else {
            match &s.routing {
                Some(route) if route.common_dir.is_some() => {
                    let blocked = route.coordinator.is_some();
                    note(
                        b,
                        format!("Saved route: {}", route_label(route.registered, blocked)),
                    );
                    heading(b, "Repository routing & repair");
                    if blocked {
                        note(
                            b,
                            "Use `crabfarm route status` in the repository to check its routing configuration.",
                        );
                    } else if route.registered {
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
                    if !blocked {
                        buttons(
                            b,
                            vec![(
                                if s.enabling_routing {
                                    "Enabling repository…"
                                } else if route.registered {
                                    "Disable repository…"
                                } else {
                                    "Enable repository…"
                                },
                                Action::RouteEnable(!route.registered),
                                enabled,
                            )],
                        );
                    }
                    if !blocked && (!route.installed || !route.on_path || route.bypassed) {
                        note(b, route.summary());
                        note(
                            b,
                            "Repository registration is saved separately from dispatcher readiness. Use Set up & repair to repair setup; registration does not override a routing bypass.",
                        );
                    }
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
            if s.routing
                .as_ref()
                .is_none_or(|route| route.coordinator.is_none())
            {
                buttons(b, vec![("Set up & repair", Action::Maintenance, enabled)]);
                note(
                    b,
                    "Repair enables this repository and all its worktrees and installs a missing dispatcher, updating user PATH on Windows. Only repair trusted folders.",
                );
            }
            if self.checked_row.is_none() {
                self.compose_check_results(b, true);
            }
        }
        self.compose_inventory(b);
    }

    fn compose_check_results(&self, b: &mut Vec<Block>, repository: bool) {
        use crabfarm::doctor::{Fix, Level};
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
        if let Some(message) = s.startup_message {
            note(b, message);
            if let Some(Block::Text { success, .. }) = b.last_mut() {
                *success = true;
            }
        }
        if let Some(message) = s.user_path_message {
            note(b, message);
            if let Some(Block::Text { success, .. }) = b.last_mut() {
                *success = true;
            }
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
            if f.can_align_user_path && cfg!(windows) {
                buttons(
                    b,
                    vec![(
                        "Fix user PATH…",
                        Action::Confirm(Confirmation::AlignUserPath),
                        !self.state.busy,
                    )],
                );
            }
            if f.fix == Some(Fix::RepairAutostart) {
                buttons(
                    b,
                    vec![(
                        "Repair startup…",
                        Action::Confirm(Confirmation::RepairStartup),
                        !self.state.busy
                            && self
                                .state
                                .snapshot
                                .as_ref()
                                .is_some_and(|s| s.autostart.is_ok()),
                    )],
                );
            }
            if self.diagnostic_details
                && let Some(hint) = &f.hint
            {
                note(b, hint);
            }
        }
        if repository && let Some(route) = &self.state.routing {
            if !route.installed || (!route.on_path && cfg!(windows)) {
                note(
                    b,
                    if route.coordinator.is_some() {
                        "Wrapper routing unavailable. Refresh the Cargo dispatcher, then check with `crabfarm route status`."
                    } else {
                        route.summary()
                    },
                );
                buttons(
                    b,
                    vec![(
                        "Repair Cargo dispatcher…",
                        Action::Confirm(Confirmation::RouteInstall(true)),
                        !self.state.busy,
                    )],
                );
            }
            if route.bypassed {
                note(
                    b,
                    "Routing is disabled by CRABFARM_ROUTE=off. Remove that environment override and reopen Crabfarm; reinstalling the dispatcher cannot override it.",
                );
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
        let enabled_count = repositories
            .iter()
            .filter(|r| r.enabled && r.coordinator.is_none())
            .count();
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
            let blocked = repository.coordinator.is_some();
            let routed = repository.enabled && !blocked;
            if !match self.repository_filter {
                RepositoryFilter::All => true,
                RepositoryFilter::Enabled => routed,
                RepositoryFilter::Disabled => !routed,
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
                    if routed {
                        "Unavailable · enabled"
                    } else {
                        "Unavailable · disabled"
                    },
                    Tone::Attention,
                )
            } else if blocked {
                (ROUTING_UNAVAILABLE, Tone::Attention)
            } else if routed {
                (route_label(true, false), Tone::Success)
            } else {
                (route_label(false, false), Tone::Neutral)
            };
            b.push(Block::Badges(vec![Badge::Status(label, tone)]));
            if !repository.available {
                note(b, format!("Saved route: {}", route_label(routed, blocked)));
            }
            let readable = display_path(&repository.path);
            note(b, &readable);
            if !repository.available {
                note(
                    b,
                    "Path missing: choose an existing repository or worktree above to check again.",
                );
            } else if blocked {
                note(
                    b,
                    "Wrapper routing unavailable. Check with `crabfarm route status`.",
                );
            } else if !routed {
                note(b, "Enable routing to run repository tests.");
            }
            buttons(
                b,
                vec![
                    (
                        if routed {
                            "Disable repository…"
                        } else {
                            "Enable repository…"
                        },
                        Action::Repository(index, RepositoryAction::RouteEnable(!routed)),
                        enabled && repository.available && !blocked,
                    ),
                    (
                        "Check only",
                        Action::Repository(index, RepositoryAction::Diagnostics),
                        enabled && repository.available,
                    ),
                    (
                        "Set up & repair",
                        Action::Repository(index, RepositoryAction::Maintenance),
                        enabled && repository.available && !blocked,
                    ),
                    (
                        "Test repository…",
                        Action::Confirm(Confirmation::RepositoryTest(index, false)),
                        enabled && repository.available && routed,
                    ),
                    (
                        "Test demo worktree…",
                        Action::Confirm(Confirmation::RepositoryTest(index, true)),
                        enabled && repository.available && routed,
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
                note(b, format!("Latest repository test result: {message}"));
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
