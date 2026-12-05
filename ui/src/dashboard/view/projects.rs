//! Cargo routing, project setup and diagnostic metadata.

use super::super::dialogs::{heading, note};
use super::super::{Action, Block, Dashboard, Input};
use super::pages::buttons;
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
        heading(b, "Repository (optional)");
        b.push(Block::Input(Input::Project, "Repository or worktree path"));
        buttons(b, vec![("Choose folder…", Action::Browse, enabled)]);
        note(
            b,
            if self.selected_repository().is_some() {
                "Set up & repair installs Cargo routing if needed and enables this trusted repository and all its worktrees. No project files change."
            } else {
                "Choose a trusted repository to include Cargo setup."
            },
        );
        if self.selected_repository().is_some() {
            note(
                b,
                if cfg!(windows) {
                    "Updates user PATH if installation is needed. Restart terminals and this app afterward."
                } else {
                    "If installation is needed, add the Cargo dispatcher to your shell PATH (see details)."
                },
            );
        }
        if s.checked {
            note(
                b,
                format!(
                    "Last checks: {} findings · {issues} need attention",
                    s.findings.len()
                ),
            );
            if let Some(route) = &s.routing
                && self.selected_repository().is_some()
            {
                note(b, route.summary());
            }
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
        buttons(
            b,
            vec![(
                if self.advanced_setup {
                    "Hide advanced controls"
                } else {
                    "Advanced controls"
                },
                Action::AdvancedSetup,
                true,
            )],
        );
        if self.advanced_setup {
            heading(b, "Cargo routing controls");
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
            buttons(
                b,
                vec![
                    (
                        "Enable repository…",
                        Action::RouteEnable(true),
                        enabled && self.selected_repository().is_some(),
                    ),
                    (
                        "Disable repository…",
                        Action::RouteEnable(false),
                        enabled && self.selected_repository().is_some(),
                    ),
                ],
            );
            note(
                b,
                "Only build, check, test and clippy are routed. CRABFARM_ROUTE=off temporarily bypasses routing. Quitting does not disable it.",
            );
        }
    }
}
