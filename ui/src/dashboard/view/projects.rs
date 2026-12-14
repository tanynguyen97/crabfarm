//! Cargo routing, project setup and diagnostic metadata.

use super::super::dialogs::{heading, note};
use super::super::{Action, Badge, Block, Dashboard, Input, RepositoryAction, RepositoryFilter};
use super::machines::Tone;
use super::pages::{buttons, display_path};
use crate::state::Confirmation;

impl Dashboard {
    pub(in crate::dashboard) fn compose_projects(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
        let issues = s
            .findings
            .iter()
            .filter(|f| f.level >= crabfarm::doctor::Level::Warn)
            .count();
        heading(b, "Choose a repository");
        b.push(Block::Input(Input::Project, "Repository or worktree path"));
        buttons(
            b,
            vec![
                ("Choose folder…", Action::Browse, enabled),
                (
                    if self.selected_repository().is_some() {
                        "Check & remember"
                    } else {
                        "Check machine"
                    },
                    Action::Diagnostics,
                    enabled,
                ),
            ],
        );
        note(
            b,
            "Choose a trusted Git folder or paste its path. Checking saves it here without changing project files.",
        );
        if self.selected_repository().is_some() {
            match &s.routing {
                Some(route) if route.common_dir.is_some() => {
                    if route.registered {
                        note(
                            b,
                            "Repository enabled · This repository and all its worktrees are registered for Cargo routing.",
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
                            } else if route.registered {
                                "Disable repository…"
                            } else {
                                "Enable repository…"
                            },
                            Action::RouteEnable(!route.registered),
                            enabled,
                        )],
                    );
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
                        note(b, format!("Selected coordinator: {peer}"));
                    }
                    if !route.remote_capable {
                        note(
                            b,
                            "Install or refresh the dispatcher in Set up & repair before enabling Remote Build.",
                        );
                    }
                    note(
                        b,
                        "Run build, check, test and clippy on one coordinator for all worktrees. Unlike Prefer remote, this never retries locally. Each workspace needs approval. Refresh the dispatcher with crabfarm route install before use.",
                    );
                    b.push(Block::Input(
                        Input::Coordinator,
                        "Coordinator name or node ID",
                    ));
                    buttons(
                        b,
                        vec![(
                            "Use Remote Build",
                            Action::RouteRemote,
                            enabled && route.remote_capable && !self.coordinator.trim().is_empty(),
                        )],
                    );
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
        if matches!(s.tab, crate::model::Tab::Repositories) {
            self.compose_inventory(b);
        }
        self.compose_repository_setup(b, issues);
        self.compose_diagnostics(b, issues);
    }

    fn compose_diagnostics(&self, b: &mut Vec<Block>, issues: usize) {
        use crabfarm::doctor::Level;
        let s = &self.state;
        let progress = s.check_progress();
        if progress.is_none() && !s.checked && s.maintenance_message.is_empty() {
            return;
        }
        heading(b, "Diagnostics");
        if let Some(message) = progress {
            note(b, message);
            return;
        }
        if !s.maintenance_message.is_empty() {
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
        if self.diagnostic_details {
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
                ("Routing enabled", Tone::Success)
            } else {
                ("Routing disabled", Tone::Neutral)
            };
            b.push(Block::Badges(vec![Badge::Status(label, tone)]));
            let readable = display_path(&repository.path);
            note(b, &readable);
            if !repository.available {
                note(
                    b,
                    "Path missing: choose an existing repository or worktree above to check again.",
                );
            } else if repository.remote_build {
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
                            && !repository.remote_build,
                    ),
                    (
                        "Test demo worktree…",
                        Action::Confirm(Confirmation::RepositoryTest(index, true)),
                        enabled
                            && repository.available
                            && repository.enabled
                            && !repository.remote_build,
                    ),
                ],
            );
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

    fn compose_repository_setup(&self, b: &mut Vec<Block>, issues: usize) {
        let s = &self.state;
        let enabled = !s.busy;
        let route_attention = self.selected_repository().is_some()
            && s.routing.as_ref().is_some_and(|r| {
                !r.installed || !r.on_path || !r.registered || r.bypassed || r.common_dir.is_none()
            });
        heading(
            b,
            if s.check_progress().is_some() {
                "Checks running"
            } else if !s.checked {
                "Keep your setup ready"
            } else if issues > 0 || route_attention {
                "Setup needs attention"
            } else {
                "Checks passed"
            },
        );
        note(
            b,
            if self.selected_repository().is_some() {
                "Repair enables the folder above and all its worktrees. It installs a missing dispatcher, updating user PATH on Windows. Only repair repositories you trust."
            } else {
                "Run maintenance to apply supported fixes and verify machine setup."
            },
        );
        buttons(
            b,
            vec![(
                if s.busy {
                    "Working…"
                } else if self.selected_repository().is_some() {
                    "Set up & repair"
                } else {
                    "Run maintenance"
                },
                Action::Maintenance,
                enabled,
            )],
        );
        note(
            b,
            "Starts the farm node if needed and clears temporary connection delays.",
        );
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
        note(
            b,
            if cfg!(windows) {
                "Installation updates user PATH. Restart terminals and this app afterward."
            } else {
                "After installation, add the dispatcher to your shell PATH using the printed instructions."
            },
        );
    }
}
