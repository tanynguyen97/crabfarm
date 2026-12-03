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

impl Dashboard {
    pub(super) fn rebuild(&mut self) {
        let mut blocks = self.compose_page();
        // Keep cursor/selection while unchanged metadata is refreshed.
        preserve_text(&mut blocks, &mut self.blocks);
        self.blocks = blocks;
        let mut dialog = self.compose_dialog();
        preserve_text(&mut dialog, &mut self.dialog_blocks);
        self.dialog_blocks = dialog;
        if self.status.text() != self.state.message {
            self.status = text_editor::Content::with_text(&self.state.message);
        }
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
                    format!(
                        "{} connected · {} remote slots available",
                        overview.connected, overview.slots
                    ),
                );
                buttons(
                    &mut b,
                    vec![("View machines", Action::Tab(Tab::Machines), true)],
                );
                b.push(Block::Chart);
                if overview.connected == 0 {
                    buttons(&mut b, vec![("Invite machines…", Action::Invite, enabled)]);
                }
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
                let status = s.routing.as_ref();
                let ready = status.is_some_and(|s| {
                    s.installed
                        && s.on_path
                        && s.registered
                        && !s.bypassed
                        && s.common_dir.is_some()
                });
                heading(
                    &mut b,
                    if ready {
                        "Last check: routing ready"
                    } else if status.is_some() {
                        "Last check: setup needs attention"
                    } else {
                        "Set up once. Build as usual."
                    },
                );
                note(
                    &mut b,
                    status.map_or_else(
                        || "Dispatcher, app PATH and repository: not checked".into(),
                        |s| {
                            format!(
                                "Dispatcher: {} · App PATH: {} · Repository: {}{}",
                                if s.installed { "Installed" } else { "Missing" },
                                if s.on_path { "Ready" } else { "Needs setup" },
                                if s.common_dir.is_none() {
                                    "Not found"
                                } else if s.registered {
                                    "Enabled"
                                } else {
                                    "Not enabled"
                                },
                                if s.bypassed {
                                    " · Bypassed by CRABFARM_ROUTE=off"
                                } else {
                                    ""
                                }
                            )
                        },
                    ),
                );
                buttons(
                    &mut b,
                    vec![("Run setup checks", Action::Diagnostics, enabled)],
                );
                heading(&mut b, "1 · Install on this machine");
                note(
                    &mut b,
                    "Install the Cargo dispatcher once. Rustup's Cargo stays intact. This adds only cargo; use crabfarm path add for the CLI command.",
                );
                buttons(
                    &mut b,
                    vec![
                        (
                            "Install dispatcher…",
                            Action::Confirm(Confirmation::RouteInstall(true)),
                            enabled,
                        ),
                        (
                            "Remove…",
                            Action::Confirm(Confirmation::RouteInstall(false)),
                            enabled,
                        ),
                    ],
                );
                note(
                    &mut b,
                    "Changes user PATH on Windows. Restart terminals and this app afterwards.",
                );
                heading(&mut b, "2 · Enable a repository");
                b.push(Block::Input(
                    Input::Project,
                    "Absolute repository or worktree path",
                ));
                buttons(
                    &mut b,
                    vec![
                        ("Choose folder…", Action::Browse, enabled),
                        ("Enable routing…", Action::RouteEnable(true), enabled),
                        ("Disable…", Action::RouteEnable(false), enabled),
                    ],
                );
                note(
                    &mut b,
                    "Applies to the repository and all its worktrees. No project files change.",
                );
                heading(&mut b, "3 · Verify routing");
                buttons(&mut b, vec![("Check routing", Action::RouteCheck, enabled)]);
                if let Some(status) = status {
                    note(&mut b, status.summary());
                    note(
                        &mut b,
                        format!(
                            "Checked Git common directory: {}",
                            status
                                .common_dir
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| "No repository found".into())
                        ),
                    );
                }
                note(
                    &mut b,
                    "Checks this app's PATH, not shell aliases or absolute IDE Cargo paths. Restart after PATH setup; also run crabfarm route status in your terminal.",
                );
                heading(&mut b, "Diagnostics");
                buttons(
                    &mut b,
                    vec![("Run checks again", Action::Diagnostics, enabled)],
                );
                if s.findings.is_empty() {
                    note(&mut b, "No checks run yet. No repairs are made.");
                }
                let mut findings: Vec<_> = s.findings.iter().collect();
                findings.sort_by_key(|f| std::cmp::Reverse(f.level));
                for f in findings {
                    note(&mut b, format!("{:?}: {}", f.level, f.text));
                    if let Some(hint) = &f.hint {
                        note(&mut b, hint);
                    }
                }
                note(
                    &mut b,
                    "Share a secret-free report: crabfarm doctor --dump. Only build, check, test and clippy are routed. CRABFARM_ROUTE=off temporarily bypasses routing. Quitting does not disable it.",
                );
            }
            Tab::Cache => {
                heading(&mut b, "Local storage");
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
                    vec![("Open cache folder", Action::OpenCache, enabled)],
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
            let pages = filtered.len().div_ceil(100).max(1);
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
            for job in filtered.into_iter().skip(index * 100).take(100) {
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

    fn render_blocks<'a>(&'a self, blocks: &'a [Block], dialog: bool) -> Element<'a, Message> {
        let mut content = column![].spacing(10).width(Length::Fill);
        for (index, block) in blocks.iter().enumerate() {
            let interactive = dialog || self.state.dialog.is_none();
            let element: Element<'a, Message> = match block {
                Block::Text {
                    content,
                    size,
                    height,
                } => {
                    let mut editor = text_editor(content)
                        .size(*size)
                        .height(if *height == 0. {
                            Length::Shrink
                        } else {
                            Length::Fixed(*height)
                        })
                        .style(|theme: &Theme, _| text_editor::Style {
                            background: Color::TRANSPARENT.into(),
                            border: iced::Border::default(),
                            value: theme.palette().text,
                            placeholder: theme.palette().text,
                            selection: theme.extended_palette().primary.weak.color,
                        });
                    if interactive {
                        editor = editor.on_action(move |action| Message::Text(index, action));
                    }
                    editor.into()
                }
                Block::Buttons(actions) => {
                    let mut items = widget::Row::new().spacing(6);
                    for (label, action, enabled) in actions {
                        let mut control = button(text(*label).size(13));
                        let selected = match action {
                            Action::Theme(choice) => *choice == self.state.theme,
                            Action::BuildMode(mode) => self
                                .state
                                .snapshot
                                .as_ref()
                                .is_some_and(|s| s.settings.build_mode() == *mode),
                            Action::Destination(filter) => *filter == self.filters.destination,
                            Action::Status(filter) => *filter == self.filters.status,
                            _ => false,
                        };
                        if !selected {
                            control = control.style(button::secondary);
                        }
                        if *enabled && (dialog || self.state.dialog.is_none()) {
                            control = control.on_press(Message::Act(*action));
                        }
                        items = items.push(control);
                    }
                    items.wrap().into()
                }
                Block::Input(input, placeholder) => {
                    let (value, id) = match input {
                        Input::Project => (self.project.as_str(), "project".into()),
                        Input::Search => (self.search.as_str(), "search".into()),
                        Input::Name => (self.name.as_str(), "machine-name".into()),
                        Input::Address => (self.address.as_str(), "invite-address".into()),
                        Input::Code => (
                            self.code.as_str(),
                            format!("join-code-{}", self.code_generation),
                        ),
                    };
                    let mut editor = text_input(placeholder, value)
                        .id(iced::widget::Id::from(id))
                        .secure(matches!(input, Input::Code));
                    let input = *input;
                    if !self.state.busy && (dialog || self.state.dialog.is_none()) {
                        editor = editor.on_input(move |s| Message::Input(input, Zeroizing::new(s)));
                        if matches!(input, Input::Name | Input::Code) {
                            editor = editor.on_submit(Message::Act(Action::Submit));
                        }
                    }
                    column![text(*placeholder).size(13), editor]
                        .spacing(4)
                        .into()
                }
                Block::Chart => {
                    let bins = self.state.job_history.bins(self.state.sampled_at);
                    let current = bins.last().copied().flatten();
                    column![
                        text(current.map_or_else(
                            || "Running jobs · no live status".into(),
                            |c| format!(
                                "Running jobs · Local: {} · Delegated: {} · Serving: {}",
                                c.local, c.remote, c.serving
                            )
                        ))
                        .size(14),
                        widget::canvas(Chart(bins)).width(Length::Fill).height(88),
                        row![
                            text("3 min ago").size(12),
                            Space::new().width(Length::Fill),
                            text("Now").size(12)
                        ]
                    ]
                    .spacing(4)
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
                    let mut cells_row = row![].spacing(4);
                    for (cell, (value, width)) in cells
                        .iter()
                        .zip([180., 150., 110., 176., 72., 200.])
                        .enumerate()
                    {
                        let mut editor = text_editor(value).size(12).width(width).height(32);
                        if interactive {
                            editor = editor.on_action(move |a| Message::Cell(index, cell, a));
                        }
                        cells_row = cells_row.push(editor);
                    }
                    scrollable(cells_row)
                        .direction(scrollable::Direction::Horizontal(
                            scrollable::Scrollbar::new(),
                        ))
                        .into()
                }
            };
            content = content.push(element);
        }
        content.into()
    }

    pub(crate) fn view(&self, _: window::Id) -> Element<'_, Message> {
        let s = &self.state;
        let mut nav = column![text("crabfarm").size(24)].spacing(8);
        for tab in Tab::ALL {
            let mut control = button(text(tab.title()).size(14)).width(Length::Fill);
            if s.dialog.is_none() {
                control = control.on_press(Message::Act(Action::Tab(tab)));
            }
            if s.tab == tab {
                control = control.style(button::primary);
            } else {
                control = control.style(button::secondary);
            }
            nav = nav.push(control);
        }
        let mut actions = column![].spacing(8);
        let mut add = |label, action| {
            let mut control = button(text(label).size(13)).width(Length::Fill);
            if !s.busy && s.dialog.is_none() {
                control = control.on_press(Message::Act(action));
            }
            actions = std::mem::replace(&mut actions, column![]).push(control);
        };
        if let Some(snapshot) = &s.snapshot {
            if !snapshot.in_farm {
                add("Create / join farm…", Action::Setup);
            } else if !snapshot.running {
                add("Start node", Action::Start);
            }
            if snapshot.running {
                add("Stop node…", Action::Confirm(Confirmation::Stop));
            }
        }
        let sidebar = container(
            column![
                scrollable(nav).height(Length::Fill),
                actions,
                text(concat!(
                    "v",
                    env!("CARGO_PKG_VERSION"),
                    " · ",
                    env!("CRABFARM_BUILD_CHANNEL")
                ))
                .size(12)
            ]
            .spacing(12),
        )
        .width(180)
        .height(Length::Fill)
        .padding(14)
        .style(container::bordered_box);
        let page = container(
            scrollable(
                container(self.render_blocks(&self.blocks, false))
                    .max_width(880)
                    .padding(16)
                    .center_x(Length::Fill),
            )
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill);
        let mut status = text_editor(&self.status)
            .size(13)
            .height(Length::Shrink)
            .max_height(64);
        if s.dialog.is_none() {
            status = status.on_action(|a| Message::Text(usize::MAX, a));
        }
        let base: Element<'_, Message> = column![
            row![sidebar, page].height(Length::Fill),
            container(status).padding(8)
        ]
        .height(Length::Fill)
        .into();
        if let Some(dialog) = s.dialog {
            let stopped = s.snapshot.as_ref().is_some_and(|s| !s.running);
            let label = match dialog {
                Dialog::Setup => "Create / join",
                Dialog::JoinFarm => "Continue…",
                Dialog::JoinFarmConfirm => "Leave and join",
                _ => "Confirm",
            };
            let mut controls = row![].spacing(10);
            if !matches!(dialog, Dialog::Invite) {
                let mut submit = button(label);
                if !s.busy
                    && (!matches!(dialog, Dialog::JoinFarm | Dialog::JoinFarmConfirm) || stopped)
                {
                    submit = submit.on_press(Message::Act(Action::Submit));
                }
                controls = controls.push(submit);
            }
            controls = controls.push(button("Cancel").on_press(Message::Act(Action::CloseDialog)));
            let modal = container(
                column![
                    scrollable(self.render_blocks(&self.dialog_blocks, true)).height(Length::Fill),
                    controls
                ]
                .spacing(12),
            )
            .padding(20)
            .width(480)
            .height(Length::Fill)
            .max_height(480)
            .style(container::bordered_box);
            let overlay = container(modal)
                .padding(20)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Color::from_rgba(0., 0., 0., 0.45).into()),
                    ..Default::default()
                });
            widget::stack![base, widget::opaque(overlay)].into()
        } else {
            base
        }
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
        _: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<widget::canvas::Geometry> {
        let mut frame = widget::canvas::Frame::new(renderer, bounds.size());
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
                    (c.remote, Color::from_rgb8(20, 184, 166)),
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
