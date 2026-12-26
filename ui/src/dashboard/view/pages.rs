//! Page metadata composition and selectable-text preservation.

use super::super::dialogs::{heading, note};
use super::super::{Action, Block, Dashboard, SettingsSection, Tab};
use super::activity::ActivityCells;
use super::machines::Metric;
use iced::widget::text_editor;

pub(in crate::dashboard) fn buttons(
    b: &mut Vec<Block>,
    actions: Vec<(&'static str, Action, bool)>,
) {
    b.push(Block::Buttons(actions));
}

impl Dashboard {
    pub(in crate::dashboard) fn rebuild(&mut self) {
        self.rebuild_page();
        self.rebuild_dialog();
        if self.status.text() != self.state.message {
            self.status = text_editor::Content::with_text(&self.state.message);
        }
    }

    /// Recompose only the main page. Dialog input does not need to pay this cost.
    pub(in crate::dashboard) fn rebuild_page(&mut self) {
        self.activity_highlights.observe(
            self.state.snapshot.as_deref(),
            std::time::Instant::now(),
            self.active
                && !self.hidden
                && self.state.tab == Tab::Activity
                && self.state.dialog.is_none(),
        );
        let mut old = std::mem::take(&mut self.blocks);
        let mut activity_cells = std::mem::take(&mut self.activity_cells);
        if self.state.tab == Tab::Activity {
            activity_cells.extend(take_activity_cells(&mut old));
        }
        let mut blocks = self.compose_page(&mut activity_cells);
        // Keep cursor/selection while unchanged metadata is refreshed.
        preserve_text(&mut blocks, &mut old);
        self.blocks = blocks;
        self.activity_cells = activity_cells;
    }

    /// Recompose only the dialog. Main-page input does not need to diff it.
    pub(in crate::dashboard) fn rebuild_dialog(&mut self) {
        let mut dialog = self.compose_dialog();
        preserve_text(&mut dialog, &mut self.dialog_blocks);
        self.dialog_blocks = dialog;
    }

    fn compose_page(&self, activity_cells: &mut ActivityCells) -> Vec<Block> {
        let s = &self.state;
        let enabled = !s.busy;
        let mut b = vec![];
        heading(&mut b, s.tab.title());
        if matches!(s.tab, Tab::Overview | Tab::Activity) {
            self.compose_repository_routing_notice(&mut b);
        }
        match s.tab {
            Tab::Overview => {
                let overview = s.overview();
                let live = s.snapshot.as_ref().is_some_and(|s| s.local.is_some());
                heading(
                    &mut b,
                    if s.snapshot.is_none() {
                        "Farm status unavailable"
                    } else if s.snapshot.as_ref().is_some_and(|s| !s.in_farm) {
                        "Create or join your farm"
                    } else if !live {
                        "Your node is not connected"
                    } else if overview.ready {
                        "Your farm is ready"
                    } else {
                        "Waiting for remote capacity"
                    },
                );
                note(
                    &mut b,
                    if live {
                        format!(
                            "{} connected · {} remote slots available",
                            overview.connected, overview.slots
                        )
                    } else if s.snapshot.is_none() {
                        "Farm status is unavailable. Check Cargo routing or reopen this app.".into()
                    } else if s.snapshot.as_ref().is_some_and(|s| !s.in_farm) {
                        "Set up a farm before starting the node.".into()
                    } else {
                        "Start the node or check Cargo routing.".into()
                    },
                );
                let mut actions = vec![("View machines", Action::Tab(Tab::Machines), true)];
                if overview.connected == 0 {
                    actions.push(("Invite machines", Action::Invite, enabled));
                }
                buttons(&mut b, actions);
                if overview.attention {
                    buttons(
                        &mut b,
                        vec![(
                            "A connection needs attention: check setup",
                            Action::SettingsSection(SettingsSection::MachineSetup),
                            true,
                        )],
                    );
                }
                b.push(Block::Chart);
                heading(&mut b, "Since this node started");
                note(
                    &mut b,
                    "Session counters for this machine · categories can overlap",
                );
                if live {
                    let local = s.snapshot.as_ref().map_or(0, |snapshot| {
                        snapshot
                            .counters
                            .iter()
                            .filter(|(name, _)| name.starts_with("local."))
                            .fold(0u64, |total, (_, count)| total.saturating_add(*count))
                    });
                    let hits = s
                        .counter("cache_hit_local")
                        .saturating_add(s.counter("cache_hit_farm"));
                    let metric = |label, value: u64, detail: &str| Metric {
                        label,
                        value: value.to_string(),
                        detail: detail.into(),
                        usage: None,
                    };
                    subheading(&mut b, "Work handled");
                    b.push(Block::MachineMetrics(vec![
                        metric("Local decisions", local, "includes local retries"),
                        metric(
                            "Remote successes",
                            s.counter("remote_ok"),
                            "accepted from peers",
                        ),
                        metric("Served for peers", s.counter("served"), "executions here"),
                    ]));
                    subheading(&mut b, "Remote problems");
                    b.push(Block::MachineMetrics(vec![
                        metric(
                            "Remote fallbacks",
                            s.counter("remote_failed"),
                            "retried locally",
                        ),
                        metric(
                            "Remote compiler errors",
                            s.counter("remote_exit_nonzero"),
                            "nonzero compiler exits",
                        ),
                    ]));
                    subheading(&mut b, "Cache reuse");
                    b.push(Block::MachineMetrics(vec![
                        metric("Cache hits", hits, "local and farm"),
                        metric("Cache misses", s.counter("cache_miss"), "eligible lookups"),
                    ]));
                    note(
                        &mut b,
                        "Local decisions exclude builds that bypass this node. Activity shows retained job history from the last 7 days.",
                    );
                } else {
                    note(&mut b, "Metrics are available when the node is connected.");
                }
                buttons(
                    &mut b,
                    vec![("View activity", Action::Tab(Tab::Activity), true)],
                );
            }
            Tab::Machines => self.compose_machines(&mut b),
            Tab::Repositories => self.compose_projects(&mut b),
            Tab::Settings => self.compose_settings(&mut b),
            Tab::Activity => {
                self.compose_activity(&mut b, activity_cells);
            }
        }
        b
    }

    pub(in crate::dashboard) fn compose_repository_routing_notice(&self, b: &mut Vec<Block>) {
        if self.selected_repository().is_none() {
            return;
        }
        let Some(route) = self.state.routing.as_ref() else {
            note(
                b,
                if self.state.routing_loading() {
                    "Checking selected repository routing..."
                } else {
                    "Routing status unavailable. Check the repository under Repositories to retry."
                },
            );
            return;
        };
        if route.common_dir.is_none() {
            note(
                b,
                "Could not identify the Git repository. Choose an existing repository or worktree under Repositories.",
            );
            return;
        }
        if route.bypassed {
            note(
                b,
                "Cargo routing is bypassed for this app. Repository registration does not override a routing bypass.",
            );
        }
        if route.coordinator.is_some() {
            note(
                b,
                "Wrapper routing unavailable for this repository. See Repositories for status.",
            );
            return;
        }
        if route.registered {
            return;
        }
        heading(b, "Selected repository routing");
        note(
            b,
            "This repository is not covered by Crabfarm routing. Builds may run locally.",
        );
        note(
            b,
            "Enable only a repository you trust. This covers all its current and future worktrees on this machine. No project files change.",
        );
        buttons(
            b,
            vec![(
                if self.state.enabling_routing {
                    "Enabling repository routing..."
                } else {
                    "Enable repository routing"
                },
                Action::EnableRepositoryRouting,
                !self.state.busy,
            )],
        );
        if !route.installed || !route.on_path {
            note(b, route.summary());
            buttons(
                b,
                vec![(
                    "Check Cargo routing setup",
                    Action::SettingsSection(SettingsSection::MachineSetup),
                    true,
                )],
            );
        }
    }
}

fn subheading(b: &mut Vec<Block>, value: &str) {
    b.push(Block::Text {
        content: text_editor::Content::with_text(value),
        size: super::super::style::SUBHEADING_SIZE,
        height: 0.,
        success: false,
    });
}

fn preserve_text(new: &mut [Block], old: &mut [Block]) {
    for (new, old) in new.iter_mut().zip(old.iter_mut()) {
        match (new, old) {
            (Block::Text { content: a, .. }, Block::Text { content: b, .. })
            | (Block::ActivityPagination(a), Block::ActivityPagination(b))
                if a.text() == b.text() =>
            {
                std::mem::swap(a, b)
            }
            _ => {}
        }
    }
}

// Leave a cheap placeholder so preserve_text can still match non-row blocks by position.
fn take_activity_cells(blocks: &mut [Block]) -> ActivityCells {
    let mut rows = ActivityCells::new();
    for block in blocks {
        if matches!(block, Block::JobRow { .. })
            && let Block::JobRow { id, cells, .. } =
                std::mem::replace(block, Block::ActivityFilters)
        {
            rows.insert(id, cells);
        }
    }
    rows
}

pub(super) fn utc(seconds: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp(seconds as i64)
        .map(|d| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                d.year(),
                d.month() as u8,
                d.day(),
                d.hour(),
                d.minute(),
                d.second()
            )
        })
        .unwrap_or_else(|_| "Unknown time".into())
}

pub(in crate::dashboard) fn local_time(seconds: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp(seconds as i64)
        .map(
            |datetime| match time::UtcOffset::local_offset_at(datetime) {
                Ok(offset) => {
                    let local = datetime.to_offset(offset);
                    let total_seconds = offset.whole_seconds();
                    let sign = if total_seconds < 0 { '-' } else { '+' };
                    let absolute_seconds = total_seconds.unsigned_abs();
                    format!(
                        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC{sign}{:02}:{:02}",
                        local.year(),
                        local.month() as u8,
                        local.day(),
                        local.hour(),
                        local.minute(),
                        local.second(),
                        absolute_seconds / 3600,
                        (absolute_seconds % 3600) / 60,
                    )
                }
                Err(_) => format!("{} UTC", utc(seconds)),
            },
        )
        .unwrap_or_else(|_| "Unknown time".into())
}

pub(in crate::dashboard) fn relative_time(seconds: u64) -> String {
    super::activity::relative_start_time(
        seconds.saturating_mul(1_000),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000,
    )
}

/// Keep Windows canonical paths readable while retaining their absolute location.
pub(in crate::dashboard) fn display_path(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    if cfg!(windows) {
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        if let Some(local) = text.strip_prefix(r"\\?\") {
            return local.into();
        }
    }
    text
}
