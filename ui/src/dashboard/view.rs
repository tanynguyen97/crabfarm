//! Page composition contains metadata and typed actions, never backend calls.
use super::dialogs::{heading, note};
use super::*;
use iced::{
    Color, Element, Length,
    widget::{
        self, Space, button, column, container, row, scrollable, text, text_editor, text_input,
    },
};

fn buttons(b: &mut Vec<Block>, actions: Vec<(&'static str, Action, bool)>) {
    b.push(Block::Buttons(actions));
}

// Bound layout/event work for selectable cells; all retained jobs remain pageable.
const ACTIVITY_PAGE_SIZE: usize = 25;

impl Dashboard {
    pub(super) fn rebuild(&mut self) {
        self.rebuild_page();
        self.rebuild_dialog();
        if self.status.text() != self.state.message {
            self.status = text_editor::Content::with_text(&self.state.message);
        }
    }

    /// Recompose only the main page. Dialog input does not need to pay this cost.
    pub(super) fn rebuild_page(&mut self) {
        let mut blocks = self.compose_page();
        // Keep cursor/selection while unchanged metadata is refreshed.
        preserve_text(&mut blocks, &mut self.blocks);
        self.blocks = blocks;
    }

    /// Recompose only the dialog. Main-page input does not need to diff it.
    pub(super) fn rebuild_dialog(&mut self) {
        let mut dialog = self.compose_dialog();
        preserve_text(&mut dialog, &mut self.dialog_blocks);
        self.dialog_blocks = dialog;
    }

    fn compose_page(&self) -> Vec<Block> {
        let s = &self.state;
        let enabled = !s.busy;
        let mut b = vec![];
        heading(&mut b, s.tab.title());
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
                buttons(
                    &mut b,
                    vec![("View machines", Action::Tab(Tab::Machines), true)],
                );
                if overview.connected == 0 {
                    buttons(&mut b, vec![("Invite machines…", Action::Invite, enabled)]);
                }
                b.push(Block::Chart);
                if overview.attention {
                    buttons(
                        &mut b,
                        vec![(
                            "A connection needs attention: check setup",
                            Action::Tab(Tab::Projects),
                            true,
                        )],
                    );
                }
            }
            Tab::Machines => {
                buttons(&mut b, vec![("Invite machines…", Action::Invite, enabled)]);
                if let Some(snapshot) = &s.snapshot {
                    if let Some(local) = &snapshot.local {
                        heading(&mut b, &format!("{} · this machine", local.node_name));
                        note(
                            &mut b,
                            format!(
                                "{} · Serving: {}/{} busy · Local compiles: {}/{}",
                                local.host_triple,
                                local.slots_busy,
                                local.slots_total,
                                s.counter("running_local"),
                                s.counter("local_slots")
                            ),
                        );
                    }
                    for (info, status) in &snapshot.peers {
                        heading(&mut b, &info.node_name);
                        if let Some(status) = status {
                            let peer = snapshot.peer(info, Some(status));
                            note(
                                &mut b,
                                format!(
                                    "{} · {}/{} slots busy · {}",
                                    status.host_triple,
                                    status.slots_busy,
                                    status.slots_total,
                                    if peer.failing {
                                        "Job connections failing"
                                    } else if !peer.compatible {
                                        "Compatibility limited in the Windows-first release"
                                    } else if !peer.accepting {
                                        "Not accepting work"
                                    } else {
                                        "Connected"
                                    }
                                ),
                            );
                            let expanded = self.expanded.contains(&info.node_id);
                            buttons(
                                &mut b,
                                vec![(
                                    if expanded {
                                        "Hide details"
                                    } else {
                                        "Connection & toolchains"
                                    },
                                    Action::PeerDetails(info.node_id),
                                    true,
                                )],
                            );
                            if expanded {
                                note(
                                    &mut b,
                                    format!(
                                        "Job connection: {:?}",
                                        crabfarm::node::Reach::from_code(
                                            snapshot.counter(&format!(
                                                "reach.{}",
                                                info.node_id.to_hex()
                                            ))
                                        )
                                    ),
                                );
                                for (i, tc) in status.toolchains.iter().enumerate() {
                                    note(
                                        &mut b,
                                        format!(
                                            "{} · {}",
                                            tc.release,
                                            tc.commit_hash.chars().take(12).collect::<String>()
                                        ),
                                    );
                                    if let Some(targets) = status.targets.get(i) {
                                        note(&mut b, targets.join("\n"));
                                    }
                                }
                                if status.toolchains.is_empty() {
                                    note(&mut b, "No toolchains reported.");
                                }
                            }
                        } else {
                            note(
                                &mut b,
                                format!("Offline · last seen {} UTC", utc(info.last_seen)),
                            );
                        }
                    }
                    if snapshot.peers.is_empty() {
                        note(
                            &mut b,
                            "No remote machines yet. Invite a trusted machine to add capacity.",
                        );
                    }
                    if snapshot.in_farm {
                        buttons(
                            &mut b,
                            vec![("Join another farm…", Action::JoinFarm, enabled)],
                        );
                        note(
                            &mut b,
                            "The node must be stopped first. The old identity is backed up under left-farms.",
                        );
                    }
                } else {
                    note(&mut b, "No live machine status available.");
                }
                note(
                    &mut b,
                    "Only connect machines you own and trust. Members execute each other's build-time code.",
                );
            }
            Tab::Projects => {
                let issues = s
                    .findings
                    .iter()
                    .filter(|f| f.level >= crabfarm::doctor::Level::Warn)
                    .count();
                let route_attention = self.selected_repository().is_some()
                    && s.routing.as_ref().is_some_and(|r| {
                        !r.installed
                            || !r.on_path
                            || !r.registered
                            || r.bypassed
                            || r.common_dir.is_none()
                    });
                heading(
                    &mut b,
                    if !s.checked {
                        "Keep your setup ready"
                    } else if issues > 0 || route_attention {
                        "Setup needs attention"
                    } else {
                        "Checks passed"
                    },
                );
                note(
                    &mut b,
                    if s.maintenance_message.is_empty() {
                        "Check setup, apply supported fixes and verify the result in one step."
                    } else {
                        &s.maintenance_message
                    },
                );
                buttons(
                    &mut b,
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
                    &mut b,
                    "Starts the farm node if needed and clears temporary connection delays.",
                );
                if s.snapshot
                    .as_ref()
                    .is_some_and(|snapshot| !snapshot.in_farm)
                {
                    note(&mut b, "Create or join a farm to finish setup.");
                    buttons(
                        &mut b,
                        vec![("Create or join farm…", Action::Setup, enabled)],
                    );
                }
                heading(&mut b, "Repository (optional)");
                b.push(Block::Input(Input::Project, "Repository or worktree path"));
                buttons(&mut b, vec![("Choose folder…", Action::Browse, enabled)]);
                note(
                    &mut b,
                    if self.selected_repository().is_some() {
                        "Set up & repair installs Cargo routing if needed and enables this trusted repository and all its worktrees. No project files change."
                    } else {
                        "Choose a trusted repository to include Cargo setup."
                    },
                );
                if self.selected_repository().is_some() {
                    note(
                        &mut b,
                        if cfg!(windows) {
                            "Updates user PATH if installation is needed. Restart terminals and this app afterward."
                        } else {
                            "If installation is needed, add the Cargo dispatcher to your shell PATH (see details)."
                        },
                    );
                }
                if s.checked {
                    note(
                        &mut b,
                        format!(
                            "Last checks: {} findings · {issues} need attention",
                            s.findings.len()
                        ),
                    );
                    if let Some(route) = &s.routing
                        && self.selected_repository().is_some()
                    {
                        note(&mut b, route.summary());
                    }
                    let mut findings: Vec<_> = s
                        .findings
                        .iter()
                        .filter(|f| f.level >= crabfarm::doctor::Level::Warn)
                        .collect();
                    findings.sort_by_key(|f| std::cmp::Reverse(f.level));
                    for f in findings {
                        note(
                            &mut b,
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
                    &mut b,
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
                    heading(&mut b, "Diagnostic details");
                    if !s.checked {
                        note(&mut b, "Run maintenance or Check only to see results.");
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
                        note(&mut b, format!("{label}: {}", f.text));
                        if let Some(hint) = &f.hint {
                            note(&mut b, hint);
                        }
                    }
                    note(
                        &mut b,
                        "Checks use this app's PATH. Terminal aliases and IDE Cargo paths may differ. Share a secret-free report with crabfarm doctor --dump. Startup controls are under Settings.",
                    );
                }
                if self.diagnostic_details && !cfg!(windows) {
                    note(
                        &mut b,
                        "Run crabfarm route install in your terminal to see the PATH line for your shell profile.",
                    );
                }
                buttons(
                    &mut b,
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
                    heading(&mut b, "Cargo routing controls");
                    buttons(
                        &mut b,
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
                        &mut b,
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
                        &mut b,
                        "Only build, check, test and clippy are routed. CRABFARM_ROUTE=off temporarily bypasses routing. Quitting does not disable it.",
                    );
                }
            }
            Tab::Cache => {
                heading(&mut b, "Local storage");
                note(
                    &mut b,
                    s.snapshot.as_ref().map_or_else(
                        || "Storage folder: unavailable".into(),
                        |snapshot| {
                            format!("Storage folder: {}", display_path(&snapshot.cache_path))
                        },
                    ),
                );
                note(
                    &mut b,
                    s.cache.map_or_else(
                        || "Not measured".into(),
                        |u| {
                            format!(
                                "{:.2} GB · {} cached results",
                                u.bytes as f64 / 1_073_741_824.,
                                u.entries
                            )
                        },
                    ),
                );
                buttons(
                    &mut b,
                    vec![
                        ("Open cache folder", Action::OpenCache, enabled),
                        ("Change cache folder…", Action::ChangeCache, enabled),
                    ],
                );
                note(
                    &mut b,
                    "Usage refreshes automatically while this page is open.",
                );
                heading(&mut b, "Result reuse");
                note(
                    &mut b,
                    format!(
                        "Hits since node restart: {}",
                        if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
                            (s.counter("cache_hit_local") + s.counter("cache_hit_farm")).to_string()
                        } else {
                            "—".into()
                        }
                    ),
                );
                note(
                    &mut b,
                    "A miss is normal when compiler, inputs, arguments or paths change.",
                );
                heading(&mut b, "Clear local cache");
                note(
                    &mut b,
                    "Removes results on this machine only. Future builds repopulate it.",
                );
                buttons(
                    &mut b,
                    vec![(
                        "Clear cache…",
                        Action::Confirm(Confirmation::ClearCache),
                        enabled,
                    )],
                );
            }
            Tab::Settings => {
                heading(&mut b, "Appearance");
                buttons(
                    &mut b,
                    vec![
                        ("System", Action::Theme(ThemeChoice::System), true),
                        ("Light", Action::Theme(ThemeChoice::Light), true),
                        ("Dark", Action::Theme(ThemeChoice::Dark), true),
                    ],
                );
                note(
                    &mut b,
                    "System follows your OS. Theme applies to this session.",
                );
                heading(&mut b, "Node capacity");
                if let Some(snapshot) = &s.snapshot {
                    note(
                        &mut b,
                        format!(
                            "Serving slots: {} · Local slots: {} · Accept remote jobs: {}",
                            snapshot.settings.slots,
                            snapshot.settings.local_slots,
                            snapshot.settings.accept_remote_jobs
                        ),
                    );
                    note(
                        &mut b,
                        "Read-only. Edit config.toml and restart the node to change capacity.",
                    );
                    heading(&mut b, "Build scheduling");
                    note(
                        &mut b,
                        format!("Saved mode: {:?}", snapshot.settings.build_mode()),
                    );
                    use crabfarm::config::BuildMode;
                    buttons(
                        &mut b,
                        vec![
                            (
                                "Automatic",
                                Action::BuildMode(BuildMode::Automatic),
                                enabled,
                            ),
                            (
                                "Prefer remote",
                                Action::BuildMode(BuildMode::PreferRemote),
                                enabled,
                            ),
                            (
                                "Prefer local",
                                Action::BuildMode(BuildMode::PreferLocal),
                                enabled,
                            ),
                            ("Adaptive", Action::BuildMode(BuildMode::Adaptive), enabled),
                        ],
                    );
                    note(
                        &mut b,
                        "Automatic compares free slots and upload cost; ties go local. Prefer remote uses eligible peers. Prefer local fills local slots then spills to peers. Adaptive prefers peers and gates local starts on CPU/RAM headroom.",
                    );
                    note(
                        &mut b,
                        "Saved to config.toml. Restart the node to apply changes; saving does not stop active builds.",
                    );
                    heading(&mut b, "Startup at sign-in");
                    match snapshot.autostart {
                        Some(on) => {
                            note(&mut b, if on { "Enabled" } else { "Disabled" });
                            buttons(
                                &mut b,
                                vec![(
                                    if on {
                                        "Disable startup…"
                                    } else {
                                        "Enable startup…"
                                    },
                                    Action::Confirm(Confirmation::Startup(!on)),
                                    enabled,
                                )],
                            );
                        }
                        None => note(&mut b, "Unavailable for this data home"),
                    }
                } else {
                    note(
                        &mut b,
                        "Farm status unavailable; capacity, scheduling and startup are not shown.",
                    );
                }
                heading(&mut b, "Cargo integration");
                buttons(
                    &mut b,
                    vec![("Set up Cargo routing", Action::Tab(Tab::Projects), true)],
                );
                note(&mut b, "Quitting this app leaves the node running.");
            }
            Tab::Activity => self.compose_activity(&mut b),
        }
        b
    }

    fn compose_activity(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        if let Some(jobs) = s
            .snapshot
            .as_ref()
            .filter(|s| s.local.is_some())
            .and_then(|s| s.jobs.as_ref())
        {
            b.push(Block::Input(Input::Search, "Search crate name"));
            buttons(
                b,
                DestinationFilter::ALL
                    .into_iter()
                    .map(|f| (f.label(), Action::Destination(f), true))
                    .collect(),
            );
            buttons(
                b,
                StatusFilter::ALL
                    .into_iter()
                    .map(|f| (f.label(), Action::Status(f), true))
                    .collect(),
            );
            buttons(b, vec![("Clear filters", Action::ClearFilters, true)]);
            let filtered = self.filters.apply(jobs, &self.search);
            let pages = filtered.len().div_ceil(ACTIVITY_PAGE_SIZE).max(1);
            let index = self.activity_page.min(pages - 1);
            note(
                b,
                format!(
                    "Page {} of {pages} · {} of {} jobs · last 7 days · newest first",
                    index + 1,
                    filtered.len(),
                    jobs.len()
                ),
            );
            buttons(
                b,
                vec![
                    (
                        "Newer",
                        Action::ActivityPage(index.saturating_sub(1)),
                        index > 0,
                    ),
                    ("Older", Action::ActivityPage(index + 1), index + 1 < pages),
                ],
            );
            b.push(Block::JobRow(
                [
                    "Crate",
                    "Destination",
                    "Status",
                    "Submitted (UTC)",
                    "Elapsed",
                    "Local reason",
                ]
                .map(text_editor::Content::with_text),
            ));
            if filtered.is_empty() && !jobs.is_empty() {
                note(
                    b,
                    "No jobs match these filters. Clear filters to show all retained jobs.",
                );
            }
            for job in filtered
                .into_iter()
                .skip(index * ACTIVITY_PAGE_SIZE)
                .take(ACTIVITY_PAGE_SIZE)
            {
                let destination = match job.destination {
                    Some(crabfarm::proto::JobDestination::Remote(id)) => format!(
                        "Remote · {}",
                        s.snapshot
                            .as_ref()
                            .and_then(|s| s.peers.iter().find(|(p, _)| p.node_id == id))
                            .map(|(p, _)| p.node_name.clone())
                            .unwrap_or_else(|| id.to_hex()[..8].to_string())
                    ),
                    Some(crabfarm::proto::JobDestination::Local) => "Local".into(),
                    Some(crabfarm::proto::JobDestination::Cache) => "Cache".into(),
                    None => "Pending".into(),
                };
                b.push(Block::JobRow(
                    [
                        job.crate_name.clone(),
                        destination,
                        format!("{:?}", job.state),
                        utc(job.started_unix_ms / 1000),
                        format!("{:.2}s", job.elapsed_ms as f64 / 1000.),
                        job.local_reason
                            .map_or_else(|| "—".into(), |r| format!("{r:?}")),
                    ]
                    .map(|s| text_editor::Content::with_text(&s)),
                ));
            }
            if jobs.is_empty() {
                note(b, "No jobs retained from the last seven days.");
            }
        } else {
            note(
                b,
                "No live job history available. A node update/restart may be required.",
            );
        }
        heading(b, "Summary since node restart");
        if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
            note(
                b,
                format!(
                    "{} remote jobs completed · {} failures/retries",
                    s.counter("remote_ok"),
                    s.counter("remote_failed") + s.counter("remote_exit_nonzero")
                ),
            );
            if let Some(snapshot) = &s.snapshot {
                for (key, count) in &snapshot.counters {
                    if let Some(reason) = key.strip_prefix("local.") {
                        note(b, format!("{reason}: {count}"));
                    }
                }
            }
            note(
                b,
                "Linking, build scripts and incremental compilation normally stay local. Jobs bypassing this node are not recorded.",
            );
        } else {
            note(b, "No live counters available.");
        }
    }

    pub(super) fn render_blocks<'a>(
        &'a self,
        blocks: &'a [Block],
        dialog: bool,
    ) -> Element<'a, Message> {
        let mut content = column![].spacing(16).width(Length::Fill);
        let mut section = column![].spacing(12).width(Length::Fill);
        let mut section_len = 0;
        let mut table = None;
        for (index, block) in blocks.iter().enumerate() {
            if !matches!(block, Block::JobRow(_))
                && let Some(rows) = table.take()
            {
                section = section.push(activity_scroller(rows));
            }
            let heading = matches!(block, Block::Text { size, .. } if *size == 20.);
            if !dialog && index > 0 && (heading || matches!(block, Block::Chart)) && section_len > 0
            {
                content = content.push(
                    container(section)
                        .padding(20)
                        .width(Length::Fill)
                        .style(style::card),
                );
                section = column![].spacing(12).width(Length::Fill);
                section_len = 0;
            }
            let interactive = dialog || self.state.dialog.is_none();
            let element: Element<'a, Message> = match block {
                Block::Text {
                    content,
                    size,
                    height,
                } => {
                    let mut editor = text_editor(content)
                        .size(if index == 0 {
                            28.
                        } else if heading {
                            17.
                        } else {
                            *size
                        })
                        .font(if heading {
                            iced::Font {
                                weight: iced::font::Weight::Semibold,
                                ..Default::default()
                            }
                        } else {
                            iced::Font::default()
                        })
                        .height(if *height == 0. {
                            Length::Shrink
                        } else {
                            Length::Fixed(*height)
                        })
                        .style(move |theme: &Theme, status| text_editor::Style {
                            value: style::colors(theme).text,
                            ..style::metadata(theme, status)
                        });
                    if interactive {
                        editor = editor.on_action(move |action| Message::Text(index, action));
                    }
                    if index == 0 && !dialog {
                        row![
                            widget::canvas(NavIcon(self.state.tab, true))
                                .width(24)
                                .height(24),
                            editor
                        ]
                        .spacing(10)
                        .align_y(iced::Alignment::Center)
                        .into()
                    } else {
                        editor.into()
                    }
                }
                Block::Buttons(actions) => {
                    let mut items = widget::Row::new().spacing(6);
                    for (button_index, (label, action, enabled)) in actions.iter().enumerate() {
                        let mut control = button(text(*label).size(13)).padding([8, 12]);
                        let selected = match action {
                            Action::Theme(choice) => *choice == self.state.theme,
                            Action::CacheMode(mode) => *mode == self.cache_mode,
                            Action::BuildMode(mode) => self
                                .state
                                .snapshot
                                .as_ref()
                                .is_some_and(|s| s.settings.build_mode() == *mode),
                            Action::Destination(filter) => *filter == self.filters.destination,
                            Action::Status(filter) => *filter == self.filters.status,
                            _ => false,
                        };
                        let role = match action {
                            Action::Theme(_)
                            | Action::CacheMode(_)
                            | Action::BuildMode(_)
                            | Action::Destination(_)
                            | Action::Status(_) => style::Role::Choice(selected),
                            Action::Confirm(
                                Confirmation::RouteInstall(true) | Confirmation::Startup(true),
                            ) => style::Role::Primary,
                            Action::Confirm(_) | Action::RouteEnable(false) | Action::JoinFarm => {
                                style::Role::Danger
                            }
                            Action::Maintenance
                            | Action::GenerateInvite
                            | Action::RouteEnable(true)
                            | Action::Invite => style::Role::Primary,
                            _ => style::Role::Secondary,
                        };
                        control =
                            control.style(move |theme, status| style::control(theme, status, role));
                        let message = (*enabled && (dialog || self.state.dialog.is_none()))
                            .then_some(Message::Act(*action));
                        if let Some(message) = &message {
                            control = control.on_press(message.clone());
                        }
                        items = items.push(super::keyboard_button::wrap(
                            control,
                            format!(
                                "{dialog}-{}-{index}-{button_index}-{label}",
                                self.state.tab.title()
                            ),
                            message,
                        ));
                    }
                    items.wrap().vertical_spacing(8).into()
                }
                Block::Input(input, placeholder) => {
                    let (value, id) = match input {
                        Input::Project => (self.project.as_str(), "project".into()),
                        Input::CachePath => (self.cache_destination.as_str(), "cache-path".into()),
                        Input::Search => (self.search.as_str(), "search".into()),
                        Input::Name => (self.name.as_str(), "machine-name".into()),
                        Input::Address => (self.address.as_str(), "invite-address".into()),
                        Input::Code => (
                            self.code.as_str(),
                            format!("join-code-{}", self.code_generation),
                        ),
                    };
                    let mut editor = text_input(input.placeholder(placeholder), value)
                        .size(14)
                        .padding([10, 12])
                        .style(style::input)
                        .id(iced::widget::Id::from(id))
                        .secure(matches!(input, Input::Code));
                    let input = *input;
                    if (!self.state.busy || matches!(input, Input::Search))
                        && (dialog || self.state.dialog.is_none())
                    {
                        editor = editor.on_input(move |s| Message::Input(input, Zeroizing::new(s)));
                        if matches!(input, Input::Name | Input::Code) {
                            editor = editor.on_submit(Message::Act(Action::Submit));
                        }
                    }
                    column![
                        text(*placeholder)
                            .size(12)
                            .style(|theme| widget::text::Style {
                                color: Some(style::colors(theme).muted)
                            }),
                        editor
                    ]
                    .spacing(6)
                    .into()
                }
                Block::Chart => {
                    let bins = self.state.job_history.bins(self.state.sampled_at);
                    let current = bins.last().copied().flatten();
                    let mut legend = row![].spacing(12);
                    for (label, count, color) in [
                        (
                            "Local",
                            current.map(|c| c.local),
                            Some(Color::from_rgb8(59, 130, 246)),
                        ),
                        ("Delegated", current.map(|c| c.remote), None),
                        (
                            "Serving",
                            current.map(|c| c.serving),
                            Some(Color::from_rgb8(245, 158, 11)),
                        ),
                    ] {
                        legend = legend.push(
                            row![
                                container(Space::new().width(7).height(7)).style(move |theme| {
                                    container::Style {
                                        background: Some(
                                            color
                                                .unwrap_or_else(|| style::colors(theme).secondary)
                                                .into(),
                                        ),
                                        border: iced::Border {
                                            radius: 2.into(),
                                            ..Default::default()
                                        },
                                        ..Default::default()
                                    }
                                }),
                                text(format!(
                                    "{label}: {}",
                                    count.map_or_else(|| "—".into(), |n| n.to_string())
                                ))
                                .size(12)
                                .style(|theme| {
                                    widget::text::Style {
                                        color: Some(style::colors(theme).muted),
                                    }
                                })
                            ]
                            .spacing(5)
                            .align_y(iced::Alignment::Center),
                        );
                    }
                    column![
                        text(if current.is_some() {
                            "Running jobs"
                        } else {
                            "Running jobs · no live status"
                        })
                        .size(17)
                        .font(iced::Font {
                            weight: iced::font::Weight::Semibold,
                            ..Default::default()
                        }),
                        legend.wrap().vertical_spacing(6),
                        widget::canvas(Chart(bins)).width(Length::Fill).height(96),
                        row![
                            text("3 min ago").size(12),
                            Space::new().width(Length::Fill),
                            text("Now").size(12)
                        ]
                    ]
                    .spacing(8)
                    .into()
                }
                Block::Secret => text(if self.state.reveal {
                    self.state.invite.as_str()
                } else {
                    "••••••••••••••••••••••••"
                })
                .size(14)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .into(),
                Block::JobRow(cells) => {
                    let header = table.is_none();
                    let mut cells_row = row![].spacing(4);
                    for (cell, (value, width)) in cells
                        .iter()
                        .zip([180., 150., 110., 176., 72., 200.])
                        .enumerate()
                    {
                        // iced mutably borrows Content while drawing the editor.
                        // Style callbacks must capture metadata, never read Content.
                        let failed = !header
                            && cell == 2
                            && matches!(value.text().as_str(), "Failed" | "Disconnected");
                        let mut editor = text_editor(value)
                            .size(12)
                            .font(iced::Font {
                                weight: if header {
                                    iced::font::Weight::Semibold
                                } else {
                                    iced::font::Weight::Normal
                                },
                                ..Default::default()
                            })
                            .width(width)
                            .height(32)
                            .style(move |theme, status| text_editor::Style {
                                value: if failed {
                                    style::colors(theme).danger
                                } else {
                                    style::colors(theme).text
                                },
                                ..style::metadata(theme, status)
                            });
                        if interactive {
                            editor = editor.on_action(move |a| Message::Cell(index, cell, a));
                        }
                        cells_row = cells_row.push(editor);
                    }
                    let row = container(cells_row).style(move |theme| container::Style {
                        background: header.then(|| style::colors(theme).sidebar.into()),
                        border: iced::Border {
                            radius: 4.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    });
                    table = Some(
                        table
                            .take()
                            .unwrap_or_else(|| column![].spacing(4))
                            .push(row),
                    );
                    section_len += 1;
                    continue;
                }
            };
            if index == 0 {
                content = content.push(element);
                if !dialog {
                    content = content.push(text(page_description(self.state.tab)).size(13).style(
                        |theme| widget::text::Style {
                            color: Some(style::colors(theme).muted),
                        },
                    ));
                }
            } else {
                section = section.push(element);
                section_len += 1;
            }
        }
        if let Some(rows) = table {
            section = section.push(activity_scroller(rows));
        }
        if section_len > 0 {
            let section: Element<'a, Message> = if dialog {
                section.into()
            } else {
                container(section)
                    .padding(20)
                    .width(Length::Fill)
                    .style(style::card)
                    .into()
            };
            content = content.push(section);
        }
        content.into()
    }

    pub(crate) fn view(&self, _: window::Id) -> Element<'_, Message> {
        let s = &self.state;
        let brand = row![
            container(text("c").size(22).font(iced::Font {
                weight: iced::font::Weight::Bold,
                ..Default::default()
            }))
            .width(34)
            .height(34)
            .center_x(34)
            .center_y(34)
            .style(|theme| container::Style {
                background: Some(style::colors(theme).primary_fill.into()),
                text_color: Some(Color::BLACK),
                border: iced::Border {
                    radius: 10.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
            text("crabfarm").size(21).font(iced::Font {
                weight: iced::font::Weight::Semibold,
                ..Default::default()
            })
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);
        let mut nav = column![container(brand).padding([8, 4]), Space::new().height(4)].spacing(6);
        for tab in Tab::ALL {
            let selected = s.tab == tab;
            let mut control = button(
                row![
                    widget::canvas(NavIcon(tab, selected)).width(18).height(18),
                    text(tab.title()).size(14)
                ]
                .spacing(12)
                .align_y(iced::Alignment::Center),
            )
            .padding([9, 12])
            .width(Length::Fill)
            .style(move |theme, status| {
                style::control(theme, status, style::Role::Navigation(selected))
            });
            let message = s.dialog.is_none().then_some(Message::Act(Action::Tab(tab)));
            if let Some(message) = &message {
                control = control.on_press(message.clone());
            }
            nav = nav.push(super::keyboard_button::wrap(
                control,
                format!("nav-{}", tab.title()),
                message,
            ));
        }
        let mut actions = column![].spacing(8);
        let mut add = |label, action| {
            let role = if matches!(action, Action::Confirm(_) | Action::NodeControl) {
                style::Role::Secondary
            } else {
                style::Role::Primary
            };
            let mut control = button(text(label).size(13))
                .padding([9, 12])
                .width(Length::Fill)
                .style(move |theme, status| style::control(theme, status, role));
            let message = (!s.busy && s.dialog.is_none()).then_some(Message::Act(action));
            if let Some(message) = &message {
                control = control.on_press(message.clone());
            }
            actions = std::mem::replace(&mut actions, column![]).push(
                super::keyboard_button::wrap(control, format!("sidebar-{label}"), message),
            );
        };
        if let Some(snapshot) = &s.snapshot {
            if !snapshot.in_farm {
                add("Create / join farm…", Action::Setup);
            } else if !snapshot.running {
                add("Start node", Action::Start);
            }
            if snapshot.running {
                add("Stop/Restart node…", Action::NodeControl);
            }
        }
        let sidebar = container(
            column![
                scrollable(nav)
                    .height(Length::Fill)
                    .direction(scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new().width(6).scroller_width(6)
                    ))
                    .style(style::scroll),
                container(
                    text(if s.busy {
                        "Working…"
                    } else if s.snapshot.as_ref().is_some_and(|s| s.running) {
                        "●  Node running"
                    } else {
                        "○  Node stopped"
                    })
                    .size(12)
                )
                .padding([8, 4])
                .style(|theme| container::Style {
                    text_color: Some(style::colors(theme).muted),
                    ..Default::default()
                }),
                actions,
                text(concat!(
                    "v",
                    env!("CARGO_PKG_VERSION"),
                    " · ",
                    env!("CRABFARM_BUILD_CHANNEL")
                ))
                .size(11)
                .style(|theme| widget::text::Style {
                    color: Some(style::colors(theme).muted)
                })
            ]
            .spacing(12),
        )
        .width(200)
        .height(Length::Fill)
        .padding(14)
        .style(|theme| container::Style {
            background: Some(style::colors(theme).sidebar.into()),
            text_color: Some(style::colors(theme).text),
            ..Default::default()
        });
        let page = container(
            scrollable(
                container(self.render_blocks(&self.blocks, false))
                    .max_width(940)
                    .padding(24)
                    .center_x(Length::Fill),
            )
            .height(Length::Fill)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(6).scroller_width(6),
            ))
            .style(style::scroll),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|theme| container::Style {
            background: Some(style::colors(theme).background.into()),
            text_color: Some(style::colors(theme).text),
            ..Default::default()
        });
        let mut status = text_editor(&self.status)
            .size(12)
            .style(style::metadata)
            .height(Length::Shrink)
            .max_height(64);
        if s.dialog.is_none() {
            status = status.on_action(|a| Message::Text(usize::MAX, a));
        }
        let base: Element<'_, Message> = column![
            row![sidebar, page].height(Length::Fill),
            container(status)
                .padding([4, 14])
                .width(Length::Fill)
                .style(|theme| container::Style {
                    background: Some(style::colors(theme).surface.into()),
                    border: iced::Border {
                        color: style::colors(theme).line,
                        width: 1.,
                        ..Default::default()
                    },
                    ..Default::default()
                })
        ]
        .height(Length::Fill)
        .into();
        if let Some(dialog) = s.dialog {
            let stopped = s.snapshot.as_ref().is_some_and(|s| !s.running);
            let label = match dialog {
                Dialog::Setup => "Create / join",
                Dialog::JoinFarm => "Continue…",
                Dialog::JoinFarmConfirm => "Leave and join",
                Dialog::ChangeCache => "Review change…",
                Dialog::ChangeCacheConfirm => "Change folder",
                _ => "Confirm",
            };
            let mut controls = row![].spacing(10);
            let choices = if matches!(dialog, Dialog::NodeControl) {
                vec![
                    ("Stop", Action::Stop, style::Role::Danger),
                    ("Restart", Action::Restart, style::Role::Primary),
                ]
            } else if matches!(dialog, Dialog::Invite) {
                vec![]
            } else {
                let destructive = matches!(
                    dialog,
                    Dialog::JoinFarmConfirm
                        | Dialog::RouteEnable(false)
                        | Dialog::Confirm(
                            Confirmation::ClearCache
                                | Confirmation::RouteInstall(false)
                                | Confirmation::Startup(false)
                        )
                );
                vec![(
                    label,
                    Action::Submit,
                    if destructive {
                        style::Role::Danger
                    } else {
                        style::Role::Primary
                    },
                )]
            };
            for (label, action, role) in choices {
                let mut submit = button(label)
                    .padding([10, 16])
                    .style(move |theme, status| style::control(theme, status, role));
                let message = (!s.busy
                    && (!matches!(
                        dialog,
                        Dialog::JoinFarm
                            | Dialog::JoinFarmConfirm
                            | Dialog::ChangeCache
                            | Dialog::ChangeCacheConfirm
                    ) || stopped))
                    .then_some(Message::Act(action));
                if let Some(message) = &message {
                    submit = submit.on_press(message.clone());
                }
                controls = controls.push(super::keyboard_button::wrap(
                    submit,
                    format!("submit-{label}"),
                    message,
                ));
            }
            controls = controls.push(super::keyboard_button::wrap(
                button(if matches!(dialog, Dialog::Invite) {
                    "Done"
                } else {
                    "Cancel"
                })
                .padding([10, 16])
                .style(|theme, status| style::control(theme, status, style::Role::Secondary))
                .on_press(Message::Act(Action::CloseDialog)),
                "close-dialog".into(),
                Some(Message::Act(Action::CloseDialog)),
            ));
            let modal = container(
                column![
                    scrollable(self.render_blocks(&self.dialog_blocks, true))
                        .height(Length::Fill)
                        .direction(scrollable::Direction::Vertical(
                            scrollable::Scrollbar::new().width(6).scroller_width(6)
                        ))
                        .style(style::scroll),
                    row![Space::new().width(Length::Fill), controls]
                ]
                .spacing(12),
            )
            .padding(24)
            .width(480)
            .height(Length::Fill)
            .max_height(match dialog {
                Dialog::NodeControl | Dialog::Confirm(_) => 260,
                Dialog::RouteEnable(_) => 340,
                Dialog::JoinFarmConfirm => 360,
                Dialog::ChangeCache | Dialog::ChangeCacheConfirm => 480,
                _ => 480,
            })
            .style(style::modal);
            let overlay = container(modal)
                .padding(20)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Color::from_rgba(0., 0., 0., 0.45).into()),
                    ..Default::default()
                });
            widget::stack![
                super::keyboard_button::wrap(base, "modal-background".into(), None),
                widget::opaque(overlay)
            ]
            .into()
        } else {
            base
        }
    }
}

fn activity_scroller<'a>(rows: widget::Column<'a, Message>) -> Element<'a, Message> {
    scrollable(rows)
        .width(Length::Fill)
        .style(style::scroll)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(6).scroller_width(6),
        ))
        .into()
}

fn page_description(tab: Tab) -> &'static str {
    match tab {
        Tab::Overview => "Your build farm, at a glance.",
        Tab::Machines => "Trusted machines and the capacity they share.",
        Tab::Projects => "Set up once. Keep building with your usual Cargo commands.",
        Tab::Activity => "Follow builds, destinations and recent results.",
        Tab::Cache => "Local storage and reusable compilation results.",
        Tab::Settings => "Appearance, build preferences and startup controls.",
    }
}

struct NavIcon(Tab, bool);
impl widget::canvas::Program<Message> for NavIcon {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<widget::canvas::Geometry> {
        use widget::canvas::{Path, Stroke};
        let mut frame = widget::canvas::Frame::new(renderer, bounds.size());
        // Use one icon design at both rail (18px) and page-title (24px) sizes.
        frame.scale(bounds.width.min(bounds.height) / 18.);
        let c = style::colors(theme);
        let stroke = Stroke::default()
            .with_color(if self.1 { c.accent } else { c.muted })
            .with_width(1.5);
        let rectangle = |x, y, w, h| Path::rectangle(iced::Point::new(x, y), iced::Size::new(w, h));
        match self.0 {
            Tab::Overview => {
                for (x, y) in [(2., 2.), (10., 2.), (2., 10.), (10., 10.)] {
                    frame.stroke(&rectangle(x, y, 5., 5.), stroke);
                }
            }
            Tab::Machines => {
                frame.stroke(&rectangle(1., 2., 16., 10.), stroke);
                frame.stroke(
                    &Path::line(iced::Point::new(9., 12.), iced::Point::new(9., 16.)),
                    stroke,
                );
                frame.stroke(
                    &Path::line(iced::Point::new(5., 16.), iced::Point::new(13., 16.)),
                    stroke,
                );
            }
            Tab::Activity => {
                let path = Path::new(|p| {
                    p.move_to(iced::Point::new(1., 10.));
                    for (x, y) in [(5., 10.), (7., 3.), (10., 15.), (13., 8.), (17., 8.)] {
                        p.line_to(iced::Point::new(x, y));
                    }
                });
                frame.stroke(&path, stroke);
            }
            Tab::Cache => {
                for y in [2., 7., 12.] {
                    frame.stroke(&rectangle(2., y, 14., 4.), stroke);
                }
            }
            Tab::Projects => {
                frame.stroke(&rectangle(2., 5., 14., 11.), stroke);
                frame.stroke(&rectangle(2., 2., 6., 3.), stroke);
            }
            Tab::Settings => {
                for (y, x) in [(4., 6.), (9., 12.), (14., 7.)] {
                    frame.stroke(
                        &Path::line(iced::Point::new(2., y), iced::Point::new(16., y)),
                        stroke,
                    );
                    frame.fill(&Path::circle(iced::Point::new(x, y), 2.5), c.sidebar);
                    frame.stroke(&Path::circle(iced::Point::new(x, y), 2.5), stroke);
                }
            }
        }
        vec![frame.into_geometry()]
    }
}

fn preserve_text(new: &mut [Block], old: &mut [Block]) {
    for (new, old) in new.iter_mut().zip(old) {
        match (new, old) {
            (Block::Text { content: a, .. }, Block::Text { content: b, .. })
                if a.text() == b.text() =>
            {
                std::mem::swap(a, b)
            }
            (Block::JobRow(a), Block::JobRow(b)) => {
                for (a, b) in a.iter_mut().zip(b) {
                    if a.text() == b.text() {
                        std::mem::swap(a, b);
                    }
                }
            }
            _ => {}
        }
    }
}
fn utc(seconds: u64) -> String {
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

struct Chart([Option<crate::activity::Counts>; crate::activity::SAMPLES]);
impl widget::canvas::Program<Message> for Chart {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<widget::canvas::Geometry> {
        let mut frame = widget::canvas::Frame::new(renderer, bounds.size());
        let c = style::colors(theme);
        for fraction in [0.25, 0.5, 0.75, 1.] {
            let y = (bounds.height - 2.) * fraction;
            frame.stroke(
                &widget::canvas::Path::line(
                    iced::Point::new(0., y),
                    iced::Point::new(bounds.width, y),
                ),
                widget::canvas::Stroke::default()
                    .with_color(c.line)
                    .with_width(1.),
            );
        }
        let peak = self
            .0
            .iter()
            .flatten()
            .map(|c| c.total())
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        let width = bounds.width / self.0.len() as f32;
        for (i, counts) in self.0.iter().enumerate() {
            if let Some(c) = counts {
                let mut y = bounds.height;
                for (count, color) in [
                    (c.local, Color::from_rgb8(59, 130, 246)),
                    (c.remote, style::colors(theme).secondary),
                    (c.serving, Color::from_rgb8(245, 158, 11)),
                ] {
                    let height = (bounds.height - 2.) * count as f32 / peak;
                    y -= height;
                    frame.fill_rectangle(
                        iced::Point::new(i as f32 * width, y),
                        iced::Size::new((width - 1.).max(1.), height),
                        color,
                    );
                }
                if c.total() == 0 {
                    frame.fill_rectangle(
                        iced::Point::new(i as f32 * width, bounds.height - 2.),
                        iced::Size::new((width - 1.).max(1.), 2.),
                        Color::from_rgb8(128, 128, 128),
                    );
                }
            }
        }
        vec![frame.into_geometry()]
    }
}

/// Keep Windows canonical paths readable while retaining their absolute location.
pub(super) fn display_path(path: &std::path::Path) -> String {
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
