//! Cargo routing, project setup and diagnostic metadata.

use super::super::dialogs::{heading, note};
use super::super::{Action, Badge, Block, Dashboard, Input, RepositoryAction};
use super::machines::Tone;
use super::pages::{buttons, display_path};
use crate::state::Confirmation;

impl Dashboard {
    pub(in crate::dashboard) fn compose_projects(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
        if matches!(s.tab, crate::model::Tab::Repositories) {
            heading(b, "Repository inventory");
            note(
                b,
                "Repositories are remembered on this machine. Enable routing per repository, then run an explicit compile check when you need to verify it.",
            );
            if let Some(snapshot) = &s.snapshot {
                if snapshot.repositories.is_empty() {
                    note(
                        b,
                        "No repositories remembered yet. Choose a trusted repository or worktree below to add one.",
                    );
                } else {
                    let total = snapshot.repositories.len();
                    let enabled_count = snapshot.repositories.iter().filter(|r| r.enabled).count();
                    let unavailable = snapshot
                        .repositories
                        .iter()
                        .filter(|r| !r.available)
                        .count();
                    note(
                        b,
                        format!(
                            "{total} remembered · {enabled_count} enabled · {unavailable} unavailable"
                        ),
                    );
                }
                for (index, repository) in snapshot.repositories.iter().enumerate() {
                    let name = repository
                        .path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .filter(|name| !name.is_empty())
                        .unwrap_or("Repository");
                    heading(b, name);
                    note(b, display_path(&repository.path));
                    let (label, tone) = if !repository.available {
                        ("Unavailable", Tone::Attention)
                    } else if repository.enabled {
                        ("Routing enabled", Tone::Success)
                    } else {
                        ("Routing disabled", Tone::Neutral)
                    };
                    b.push(Block::Badges(vec![Badge::Status(label, tone)]));
                    note(
                        b,
                        if !repository.available {
                            "Unavailable · choose an existing repository or worktree to check again"
                        } else if repository.enabled {
                            "Enabled for Cargo routing"
                        } else {
                            "Enable routing to run compile tests."
                        },
                    );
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
                                enabled && repository.available && repository.enabled,
                            ),
                            (
                                "Test demo worktree…",
                                Action::Confirm(Confirmation::RepositoryTest(index, true)),
                                enabled && repository.available && repository.enabled,
                            ),
                        ],
                    );
                    if let Some((_, message)) = s
                        .repository_tests
                        .iter()
                        .find(|(path, _)| display_path(path) == display_path(&repository.path))
                    {
                        heading(b, "Latest compile test result");
                        note(b, *message);
                    }
                }
                note(
                    b,
                    "Set up & repair installs a missing Cargo dispatcher and enables that repository and all its worktrees. On Windows, installation updates user PATH; restart terminals and this app afterward. Only repair repositories you trust.",
                );
                note(
                    b,
                    "Compile tests use fresh temporary outputs with a 120-second limit and may run trusted build scripts. Local fallback is allowed; a passing test is not proof of remote execution. See Activity for actual routing.",
                );
            } else {
                note(
                    b,
                    "Repository inventory is unavailable. Waiting for status.",
                );
            }
        }
        let issues = s
            .findings
            .iter()
            .filter(|f| f.level >= crabfarm::doctor::Level::Warn)
            .count();
        heading(b, "Choose a repository");
        b.push(Block::Input(Input::Project, "Repository or worktree path"));
        buttons(b, vec![("Choose folder…", Action::Browse, enabled)]);
        note(
            b,
            "Choose a trusted Git repository or worktree. Checking remembers it; enabling routing covers all its current and future worktrees on this machine. No project files change.",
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
                    if !route.installed || !route.on_path || route.bypassed {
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
                        "Repository status unavailable. Use Check only to retry."
                    },
                ),
            }
            note(
                b,
                "Set up & repair also installs a missing Cargo dispatcher and enables this repository. Only build, check, test and clippy are routed; program and test execution stay local. Executable linking stays local unless both nodes opt in to the supported dependency-free Windows x64 MSVC profile. Quitting does not disable routing.",
            );
        } else {
            note(
                b,
                "Optional: choose a repository to view or change its routing status.",
            );
        }
        self.compose_repository_setup(b, issues);
        heading(b, "Setup checks");
        if s.checked {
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
                .filter(|f| f.level >= crabfarm::doctor::Level::Warn)
                .collect();
            findings.sort_by_key(|f| std::cmp::Reverse(f.level));
            for f in findings {
                note(
                    b,
                    format!(
                        "{}: {}",
                        if f.level == crabfarm::doctor::Level::Problem {
                            "Problem"
                        } else {
                            "Warning"
                        },
                        f.text
                    ),
                );
            }
        }
        buttons(
            b,
            vec![
                ("Check only", Action::Diagnostics, enabled),
                (
                    if self.diagnostic_details {
                        "Hide details"
                    } else {
                        "Show details"
                    },
                    Action::DiagnosticDetails,
                    true,
                ),
            ],
        );
        if self.diagnostic_details {
            heading(b, "Diagnostic details");
            if !s.checked {
                note(b, "Run maintenance or Check only to see results.");
            }
            let mut findings: Vec<_> = s.findings.iter().collect();
            findings.sort_by_key(|f| std::cmp::Reverse(f.level));
            for f in findings {
                let label = match f.level {
                    crabfarm::doctor::Level::Problem => "Problem",
                    crabfarm::doctor::Level::Warn => "Warning",
                    crabfarm::doctor::Level::Note => "Note",
                    crabfarm::doctor::Level::Ok => "OK",
                };
                note(b, format!("{label}: {}", f.text));
                if let Some(hint) = &f.hint {
                    note(b, hint);
                }
            }
            note(
                b,
                "Checks use this app's PATH. Terminal aliases and IDE Cargo paths may differ. Share a secret-free report with crabfarm doctor --dump. Startup controls are under Settings.",
            );
        }
        if self.diagnostic_details && !cfg!(windows) {
            note(
                b,
                "Run crabfarm route install in your terminal to see the PATH line for your shell profile.",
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
            if !s.checked {
                "Keep your setup ready"
            } else if issues > 0 || route_attention {
                "Setup needs attention"
            } else {
                "Checks passed"
            },
        );
        note(
            b,
            if s.maintenance_message.is_empty() {
                "Check setup, apply supported fixes and verify the result in one step."
            } else {
                &s.maintenance_message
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
            "Machine-wide Cargo integration. Repositories opt in separately above. Removing the dispatcher stops routing for all repositories but keeps their registrations saved.",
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
