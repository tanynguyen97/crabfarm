//! Dashboard presentation and tab composition; no worker or OS operations.
use super::{Action, Dashboard};
use crate::{
    activity::{DestinationFilter, StatusFilter},
    backend,
    model::{Tab, ThemeChoice},
    state::Confirmation,
};
use crabfarm::config::BuildMode;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::{ActiveTheme, Disableable, button::*};
use gpui_kit::{prelude::*, *};

/// The icon shown beside each navigation rail entry and in the page header.
/// Every name resolves to an SVG the application's asset source embeds, so a
/// tab can never render a blank icon.
pub(crate) fn tab_icon(tab: Tab) -> IconName {
    match tab {
        Tab::Overview => IconName::LayoutDashboard,
        Tab::Machines => IconName::Network,
        Tab::Projects => IconName::Route,
        Tab::Activity => IconName::Activity,
        Tab::Cache => IconName::HardDrive,
        Tab::Settings => IconName::Settings2,
    }
}

impl Dashboard {
    fn routing_page(&self, enabled: bool, cx: &Context<Self>) -> Div {
        let status = self.state.routing.as_ref();
        let ready = status.is_some_and(|s| {
            s.installed && s.on_path && s.registered && !s.bypassed && s.common_dir.is_some()
        });
        let heading = if ready {
            "Last check: routing ready"
        } else if status.is_some() {
            "Last check: setup needs attention"
        } else {
            "Set up once. Build as usual."
        };
        let summary = self
            .card(cx)
            .id("routing-readiness")
            .test_support()
            .gap_2()
            .border_color(if ready {
                cx.theme().success
            } else {
                cx.theme().border
            })
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.text(heading)),
            )
            .child(self.note(
                "Use your farm for Cargo builds in repositories you explicitly enable.",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_1()
                    .text_sm()
                    .children(
                        [
                            format!(
                                "Dispatcher: {}",
                                status.map_or("Not checked", |s| if s.installed {
                                    "Installed"
                                } else {
                                    "Missing"
                                })
                            ),
                            format!(
                                "App PATH: {}",
                                status.map_or("Not checked", |s| if s.on_path {
                                    "Ready"
                                } else {
                                    "Needs setup"
                                })
                            ),
                            format!(
                                "Repository: {}",
                                status.map_or("Not checked", |s| if s.common_dir.is_none() {
                                    "Not found"
                                } else if s.registered {
                                    "Enabled"
                                } else {
                                    "Not enabled"
                                })
                            ),
                        ]
                        .into_iter()
                        .map(|text| self.text(text)),
                    ),
            )
            .when(status.is_some_and(|s| s.bypassed), |card| {
                card.child(self.note("Routing is bypassed by CRABFARM_ROUTE=off.", cx))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(self.button(
                        "diagnose",
                        "Run setup checks",
                        Action::Diagnostics,
                        enabled,
                        cx,
                    ))
                    .child(self.note("Read-only · checks configuration and connections", cx)),
            );
        let mut verify = self
            .section("3 · Verify routing", cx)
            .child(self.note("Check the selected repository using this app's PATH.", cx))
            .child(
                self.button(
                    "route-check",
                    "Check routing",
                    Action::RouteCheck,
                    enabled,
                    cx,
                )
                .primary(),
            );
        if let Some(status) = &self.state.routing {
            verify = verify
                .child(self.note(status.summary(), cx))
                .child(self.note(
                    format!("Checked Git common directory: {}", status.common_dir.as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "No Git repository found at the checked path".into())),
                    cx,
                ));
        }
        verify = verify.child(self.note("Restart this app after PATH setup. Shell aliases and absolute IDE Cargo paths are not checked.", cx))
            .child(self.note("Also check your terminal: crabfarm route status", cx));
        div().flex().flex_col().gap_4().w_full()
            .child(summary)
            .child(self.section("1 · Install on this machine", cx)
                .child(self.note("Install the Cargo dispatcher once. Rustup's Cargo stays intact.", cx))
                .child(self.note("This adds only cargo, not the crabfarm command. Run crabfarm path add to put the command itself on PATH.", cx))
                .child(div().flex().flex_wrap().items_center().gap_2()
                    .child(self.button("route-install", "Install dispatcher…", Action::Confirm(Confirmation::RouteInstall(true)), enabled, cx).primary())
                    .child(self.button("route-uninstall", "Remove…", Action::Confirm(Confirmation::RouteInstall(false)), enabled, cx).ghost()))
                .child(self.note("Changes PATH on Windows. Restart terminals and this app afterwards.", cx)))
            .child(self.section("2 · Enable a repository", cx)
                .child(self.note("Repository or worktree directory", cx))
                .child(div().flex().items_center().gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.project).id("route-project").aria_label("Repository or worktree directory").disabled(!enabled || self.state.dialog.is_some())))
                    .child(self.button("route-browse", "Choose folder…", Action::BrowseProject, enabled, cx)))
                .child(self.note("Applies to this repository and all its worktrees. No project files change.", cx))
                .child(div().flex().flex_wrap().items_center().gap_2()
                    .child(self.button("route-enable", "Enable routing…", Action::RouteEnable(true), enabled, cx).primary())
                    .child(self.button("route-disable", "Disable…", Action::RouteEnable(false), enabled, cx).ghost())))
            .child(verify)
            .child(self.diagnostics_section(enabled, cx))
            .child(self.section("What gets routed?", cx)
                .child(self.note("Only build, check, test and clippy in enabled repositories. Other Cargo commands run normally.", cx))
                .child(self.note("Temporary bypass: CRABFARM_ROUTE=off. Quitting this app does not disable routing.", cx)))
    }
    pub(super) fn button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        action: Action,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Button {
        let dialog_action = matches!(
            action,
            Action::CloseDialog
                | Action::Submit
                | Action::GenerateInvite
                | Action::RevealInvite
                | Action::CopyInvite
        );
        let enabled = enabled && (self.state.dialog.is_none() || dialog_action);
        Button::new(id.into())
            .label(label)
            .disabled(!enabled)
            .tab_stop(enabled)
            .on_click(cx.listener(move |this, _, window, cx| this.act(action, window, cx)))
    }

    pub(super) fn card(&self, cx: &App) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .w_full()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
    }

    pub(super) fn note(&self, text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(self.text(text))
    }

    fn section(&self, title: &'static str, cx: &App) -> Div {
        self.card(cx).child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.text(title)),
        )
    }

    fn detail(&self, label: &'static str, value: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .flex()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .child(self.note(label, cx))
            .child(div().child(self.text(value)))
    }

    fn activity_page(&self, cx: &Context<Self>) -> Div {
        let s = &self.state;
        let mut page = div().flex().flex_col().gap_4().w_full();
        match s
            .snapshot
            .as_ref()
            .filter(|snapshot| snapshot.local.is_some())
            .and_then(|snapshot| snapshot.jobs.as_ref())
        {
            Some(jobs) => {
                let filtered = self
                    .job_filters
                    .apply(jobs, &self.job_search.read(cx).value());
                page =
                    page.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.job_search)
                                                .id("jobs-search")
                                                .aria_label("Search crate name")
                                                .disabled(self.state.dialog.is_some()),
                                        ),
                                    )
                                    .child(
                                        self.button(
                                            "jobs-clear",
                                            "Clear filters",
                                            Action::ClearJobFilters,
                                            true,
                                            cx,
                                        )
                                        .ghost(),
                                    ),
                            )
                            .child(div().flex().flex_wrap().gap_1().children(
                                DestinationFilter::ALL.into_iter().enumerate().map(
                                    |(i, filter)| {
                                        self.button(
                                            format!("jobs-destination-{i}"),
                                            filter.label(),
                                            Action::JobDestination(filter),
                                            true,
                                            cx,
                                        )
                                        .ghost()
                                        .h(px(28.))
                                        .when(self.job_filters.destination == filter, |b| {
                                            b.bg(cx.theme().secondary)
                                        })
                                    },
                                ),
                            ))
                            .child(
                                div().flex().flex_wrap().gap_1().children(
                                    StatusFilter::ALL
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, filter)| {
                                            self.button(
                                                format!("jobs-status-{i}"),
                                                filter.label(),
                                                Action::JobStatus(filter),
                                                true,
                                                cx,
                                            )
                                            .ghost()
                                            .h(px(28.))
                                            .when(self.job_filters.status == filter, |b| {
                                                b.bg(cx.theme().secondary)
                                            })
                                        }),
                                ),
                            ),
                    );
                page = page.child(self.note(
                    "Submitted through this node · last 7 days · newest first",
                    cx,
                ));
                let pages = filtered.len().div_ceil(100).max(1);
                let index = self.activity_page.min(pages.saturating_sub(1));
                page = page.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child(self.button(
                            "jobs-newer",
                            "Newer",
                            Action::ActivityPage(index.saturating_sub(1)),
                            index > 0,
                            cx,
                        ))
                        .child(self.text(format!(
                            "Page {} of {pages} · {} of {} jobs",
                            index + 1,
                            filtered.len(),
                            jobs.len()
                        )))
                        .child(self.button(
                            "jobs-older",
                            "Older",
                            Action::ActivityPage(index + 1),
                            index + 1 < pages,
                            cx,
                        )),
                );
                let widths = [180., 150., 110., 176., 72., 200.];
                let cell = |text: String, column: usize| {
                    div()
                        .w(px(widths[column]))
                        .flex_shrink_0()
                        .px_2()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(self.text(text))
                };
                let mut table = div().flex().flex_col().w(px(widths.iter().sum())).child(
                    div()
                        .id("jobs-table-header")
                        .test_support()
                        .flex()
                        .items_center()
                        .h(px(30.))
                        .flex_shrink_0()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .bg(cx.theme().secondary)
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .children(
                            [
                                "Crate",
                                "Destination",
                                "Status",
                                "Submitted (UTC)",
                                "Elapsed",
                                "Local reason",
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, label)| cell(label.into(), i)),
                        ),
                );
                for (row_index, job) in filtered.iter().skip(index * 100).take(100).enumerate() {
                    let destination = match job.destination {
                        Some(crabfarm::proto::JobDestination::Local) => "Local".to_string(),
                        Some(crabfarm::proto::JobDestination::Remote(id)) => {
                            let name = s
                                .snapshot
                                .as_ref()
                                .and_then(|snapshot| {
                                    snapshot.peers.iter().find(|(peer, _)| peer.node_id == id)
                                })
                                .map(|(peer, _)| crabfarm::proto::log_safe(&peer.node_name))
                                .unwrap_or_else(|| id.to_hex()[..8].to_string());
                            format!("Remote · {name}")
                        }
                        Some(crabfarm::proto::JobDestination::Cache) => "Cache".to_string(),
                        None => "Pending".to_string(),
                    };
                    let seconds = job.started_unix_ms / 1000;
                    let time = time::OffsetDateTime::from_unix_timestamp(seconds as i64)
                        .map(|date| {
                            format!(
                                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                                date.year(),
                                date.month() as u8,
                                date.day(),
                                date.hour(),
                                date.minute(),
                                date.second()
                            )
                        })
                        .unwrap_or_else(|_| "Unknown time".into());
                    let status_color = match job.state {
                        crabfarm::proto::JobState::Succeeded => cx.theme().success,
                        crabfarm::proto::JobState::Failed
                        | crabfarm::proto::JobState::Disconnected => cx.theme().danger,
                        _ => cx.theme().foreground,
                    };
                    let row = div()
                        .id(("job-row", row_index))
                        .test_support()
                        .flex()
                        .items_center()
                        .h(px(32.))
                        .flex_shrink_0()
                        .text_xs()
                        .when(row_index % 2 == 1, |row| {
                            row.bg(cx.theme().secondary.opacity(0.35))
                        })
                        .hover(|row| row.bg(cx.theme().secondary))
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(cell(job.crate_name.clone(), 0).font_weight(FontWeight::MEDIUM))
                        .child(cell(destination, 1))
                        .child(cell(format!("{:?}", job.state), 2).text_color(status_color))
                        .child(cell(time, 3).text_color(cx.theme().muted_foreground))
                        .child(
                            cell(format!("{:.2}s", job.elapsed_ms as f64 / 1000.0), 4).text_right(),
                        )
                        .child(
                            cell(
                                job.local_reason
                                    .map_or_else(|| "—".into(), |reason| format!("{reason:?}")),
                                5,
                            )
                            .text_color(cx.theme().muted_foreground),
                        );
                    table = table.child(row);
                }
                page = page.child(
                    div()
                        .id("jobs-table-scroll")
                        .test_support()
                        .w_full()
                        .min_w_0()
                        .overflow_x_scroll()
                        // Keep the wheel vertical: without this, gpui maps a
                        // wheel-down delta onto this horizontal scroller, so
                        // reading the table also slips it sideways.
                        .restrict_scroll_to_axis()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(table),
                );
                if filtered.is_empty() {
                    page = page.child(self.note(
                        if jobs.is_empty() {
                            "No jobs retained from the last seven days."
                        } else {
                            "No jobs match these filters. Clear filters to show all retained jobs."
                        },
                        cx,
                    ));
                }
            }
            None => {
                page =
                    page.child(self.text(
                        "No live job history available. A node update/restart may be required.",
                    ))
            }
        }
        if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
            page = page
                .child(
                    div()
                        .mt_4()
                        .text_xl()
                        .child(self.text("Summary since node restart")),
                )
                .child(
                    div().text_lg().child(
                        self.text(format!("{} remote jobs completed", s.counter("remote_ok"))),
                    ),
                )
                .child(self.text(format!(
                    "{} remote failures/retries",
                    s.counter("remote_failed") + s.counter("remote_exit_nonzero")
                )))
                .child(div().text_xl().child(self.text("Why work stayed local")));
            if let Some(snapshot) = &s.snapshot {
                for (key, count) in &snapshot.counters {
                    if let Some(reason) = key.strip_prefix("local.") {
                        page = page.child(self.text(format!("{reason}: {count}")));
                    }
                }
            }
            page = page.child(self.note(
                "Linking, build scripts and incremental compilation normally stay local.",
                cx,
            ));
        } else {
            page = page.child(self.text("No live counters available."));
        }
        page
    }

    fn cache_page(&self, enabled: bool, cx: &Context<Self>) -> Div {
        let s = &self.state;
        let hits = if s
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.local.is_some())
        {
            format!(
                "{}",
                s.counter("cache_hit_local") + s.counter("cache_hit_farm")
            )
        } else {
            "—".into()
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .child(
                self.section("Local storage", cx)
                    .child(
                        div()
                            .text_2xl()
                            .child(self.text(if let Some(usage) = s.cache {
                                format!("{:.2} GB", usage.bytes as f64 / 1_073_741_824.0)
                            } else {
                                "Not measured".into()
                            })),
                    )
                    .when_some(s.cache, |card, usage| {
                        card.child(self.note(format!("{} cached results", usage.entries), cx))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(self.button(
                                "cache-open",
                                "Open cache folder",
                                Action::OpenCache,
                                enabled,
                                cx,
                            ))
                            .child(self.note(
                                "Usage refreshes automatically while this page is open.",
                                cx,
                            )),
                    ),
            )
            .child(
                self.section("Result reuse", cx)
                    .child(self.detail("Hits since node restart", hits, cx))
                    .child(self.note(
                        "A miss is normal when compiler, inputs, arguments or paths change.",
                        cx,
                    )),
            )
            .child(
                self.section("Clear local cache", cx)
                    .child(self.note(
                        "Removes cached results on this machine only. Future builds repopulate it.",
                        cx,
                    ))
                    .child(self.button(
                        "cache-clear",
                        "Clear cache…",
                        Action::Confirm(Confirmation::ClearCache),
                        enabled,
                        cx,
                    )),
            )
    }

    fn diagnostics_section(&self, enabled: bool, cx: &Context<Self>) -> Div {
        use crabfarm::doctor::Level;

        let issues = self
            .state
            .findings
            .iter()
            .filter(|f| f.level >= Level::Warn)
            .count();
        let mut page = self.section("Diagnostics", cx).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(self.note(
                    if self.state.findings.is_empty() {
                        "No setup checks run yet. No repairs are made.".into()
                    } else {
                        format!(
                            "Last checks: {} findings · {issues} need attention",
                            self.state.findings.len()
                        )
                    },
                    cx,
                ))
                .child(self.button(
                    "diagnose-again",
                    "Run checks again",
                    Action::Diagnostics,
                    enabled,
                    cx,
                )),
        );
        let mut findings: Vec<_> = self.state.findings.iter().collect();
        findings.sort_by_key(|finding| std::cmp::Reverse(finding.level));
        for (index, finding) in findings.into_iter().enumerate() {
            let (label, color) = match finding.level {
                Level::Problem => ("Problem", cx.theme().danger),
                Level::Warn => ("Warning", cx.theme().warning),
                Level::Note => ("Note", cx.theme().muted_foreground),
                Level::Ok => ("OK", cx.theme().success),
            };
            let mut card = div()
                .id(("diagnostic-finding", index))
                .test_support()
                .flex()
                .flex_col()
                .gap_1()
                .py_2()
                .pl_3()
                .border_l_2()
                .border_color(color)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(self.text(label)),
                )
                .child(
                    div()
                        .id(("diagnostic-text", index))
                        .test_support()
                        .child(self.text(finding.text.clone())),
                );
            if let Some(hint) = &finding.hint {
                card = card.child(self.note(hint.clone(), cx));
            }
            page = page.child(card);
        }
        page.child(self.note("Share a secret-free report: crabfarm doctor --dump", cx))
    }

    fn settings_page(&self, enabled: bool, cx: &Context<Self>) -> Div {
        let s = &self.state;
        let mut themes = div().flex().flex_wrap().gap_2();
        for (id, label, theme) in [
            ("system", "System", ThemeChoice::System),
            ("light", "Light", ThemeChoice::Light),
            ("dark", "Dark", ThemeChoice::Dark),
        ] {
            themes = themes.child(
                self.button(id, label, Action::Theme(theme), true, cx)
                    .when(s.theme == theme, |b| b.primary()),
            );
        }
        let mut page = div().flex().flex_col().gap_4().w_full().child(
            self.section("Appearance", cx)
                .child(themes)
                .child(self.note("System follows your OS. Theme applies to this session.", cx)),
        );
        let mut config = self.section("Node capacity", cx);
        let mut scheduling = self.section("Build scheduling", cx);
        let mut startup = self.section("Startup at sign-in", cx);
        if let Some(snapshot) = &s.snapshot {
            config = config
                .child(self.detail("Serving slots", snapshot.settings.slots.to_string(), cx))
                .child(self.detail("Local slots", snapshot.settings.local_slots.to_string(), cx))
                .child(self.detail(
                    "Accept remote jobs",
                    if snapshot.settings.accept_remote_jobs {
                        "Yes"
                    } else {
                        "No"
                    },
                    cx,
                ));
            scheduling = scheduling
                .child(self.detail(
                    "Build mode (saved)",
                    match snapshot.settings.build_mode() {
                        BuildMode::Automatic => "Automatic",
                        BuildMode::PreferRemote => "Prefer remote",
                        BuildMode::PreferLocal => "Prefer local",
                        BuildMode::Adaptive => "Adaptive",
                    },
                    cx,
                ))
                .child(
                    RadioGroup::new("build-mode")
                        .selected_index(Some(match snapshot.settings.build_mode() {
                            BuildMode::Automatic => 0,
                            BuildMode::PreferRemote => 1,
                            BuildMode::PreferLocal => 2,
                            BuildMode::Adaptive => 3,
                        }))
                        .disabled(!enabled)
                        .child("Automatic")
                        .child("Prefer remote")
                        .child("Prefer local")
                        .child("Adaptive")
                        .on_change(cx.listener(|this, index, window, cx| {
                            let mode = match *index {
                                1 => BuildMode::PreferRemote,
                                2 => BuildMode::PreferLocal,
                                3 => BuildMode::Adaptive,
                                _ => BuildMode::Automatic,
                            };
                            if this
                                .state
                                .snapshot
                                .as_ref()
                                .is_some_and(|snapshot| snapshot.settings.build_mode() != mode)
                            {
                                this.act(Action::BuildMode(mode), window, cx);
                            }
                        })),
                );
            startup = startup.child(self.note(
                match snapshot.autostart {
                    Some(true) => "Enabled",
                    Some(false) => "Disabled",
                    None => "Unavailable for this data home",
                },
                cx,
            ));
        } else {
            config =
                config.child(self.note("Farm status is unavailable; capacity is not shown.", cx));
            scheduling = scheduling.child(self.note(
                "Farm status is unavailable; build scheduling is not shown.",
                cx,
            ));
            startup = startup.child(self.note("Startup status unavailable.", cx));
        }
        config = config.child(self.note(
            "Read-only. Edit config.toml and restart the node to change capacity.",
            cx,
        ));
        if let Some(autostart) = s.snapshot.as_ref().and_then(|s| s.autostart) {
            let (id, label) = if autostart {
                ("startup-disable", "Disable startup…")
            } else {
                ("startup-enable", "Enable startup…")
            };
            startup = startup.child(self.button(
                id,
                label,
                Action::Confirm(Confirmation::Startup(!autostart)),
                enabled,
                cx,
            ));
        }
        scheduling = scheduling
            .child(self.note("Automatic: compare free slots and upload cost; ties go local. Prefer remote: eligible jobs use the best peer with a free slot. Prefer local: use a free local slot first, then spill to peers when local capacity is full. Adaptive: prefer eligible peers; queue local compilers until CPU and memory headroom are available.", cx))
            .child(self.note("Saved to config.toml. Restart the node to apply changes; saving does not stop active builds.", cx));
        page = page.child(config).child(scheduling).child(startup);
        page.child(
            self.section("Cargo integration", cx)
                .child(self.button(
                    "routing-settings",
                    "Set up Cargo routing",
                    Action::Tab(Tab::Projects),
                    true,
                    cx,
                ))
                .child(self.note("Quitting this app leaves the node running.", cx)),
        )
    }

    fn overview_page(&self, cx: &Context<Self>) -> Div {
        let state = self.state.overview();
        let live = self
            .state
            .snapshot
            .as_ref()
            .is_some_and(|s| s.local.is_some());
        let in_farm = self.state.snapshot.as_ref().is_some_and(|s| s.in_farm);
        let heading = if self.state.snapshot.is_none() {
            "Farm status unavailable"
        } else if !in_farm {
            "Create or join your farm"
        } else if !live {
            "Your node is not connected"
        } else if state.ready {
            "Your farm is ready"
        } else {
            "Waiting for remote capacity"
        };
        let mut page = div().flex().flex_col().gap_4().w_full().child(
            self.card(cx)
                .gap_2()
                .border_color(if live && state.ready {
                    cx.theme().success
                } else {
                    cx.theme().border
                })
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.text(heading)),
                )
                .child(self.note(
                    if live {
                        format!(
                            "{} connected · {} remote slots available",
                            state.connected, state.slots
                        )
                    } else if self.state.snapshot.is_none() {
                        "Farm status is unavailable. Check Cargo routing or reopen this app.".into()
                    } else if !in_farm {
                        "Set up a farm before starting the node.".into()
                    } else {
                        "Start the node or check Cargo routing.".into()
                    },
                    cx,
                ))
                .child(self.button(
                    "machines",
                    "View machines",
                    Action::Tab(Tab::Machines),
                    true,
                    cx,
                )),
        );
        page = page.child(self.running_jobs_chart(cx));
        if state.attention {
            page = page.child(
                self.button(
                    "attention",
                    "A job connection needs attention: Check setup",
                    Action::Tab(Tab::Projects),
                    true,
                    cx,
                )
                .warning(),
            );
        }
        page
    }

    fn running_jobs_chart(&self, cx: &Context<Self>) -> Div {
        let bins = self.state.job_history.bins(self.state.sampled_at);
        let current = bins.last().copied().flatten();
        let peak = bins
            .iter()
            .flatten()
            .map(|c| c.total())
            .max()
            .unwrap_or(0)
            .max(1);
        let colors = [rgb(0x3b82f6), rgb(0x14b8a6), rgb(0xf59e0b)];
        let mut chart = div()
            .id("running-jobs-chart")
            .test_support()
            .flex()
            .items_end()
            .gap_px()
            .w_full()
            .h(px(88.))
            .border_b_1()
            .border_color(cx.theme().border);
        for counts in bins {
            let mut bar = div()
                .flex()
                .flex_col()
                .justify_end()
                .flex_1()
                .min_w_0()
                .h_full();
            if let Some(counts) = counts {
                for (count, color) in [counts.serving, counts.remote, counts.local]
                    .into_iter()
                    .zip(colors.into_iter().rev())
                {
                    if count > 0 {
                        bar = bar.child(
                            div()
                                .w_full()
                                .h(px(84. * count as f32 / peak as f32))
                                .bg(color),
                        );
                    }
                }
                if counts.total() == 0 {
                    bar = bar.child(div().w_full().h(px(2.)).bg(cx.theme().border));
                }
            }
            chart = chart.child(bar);
        }
        let mut legend = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground);
        for (label, count, color) in [
            ("Local", current.map(|c| c.local), colors[0]),
            ("Delegated", current.map(|c| c.remote), colors[1]),
            ("Serving", current.map(|c| c.serving), colors[2]),
        ] {
            legend = legend.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(8.)).rounded_full().bg(color))
                    .child(self.text(format!(
                        "{label}: {}",
                        count.map_or_else(|| "—".into(), |c| c.to_string())
                    ))),
            );
        }
        self.card(cx)
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.text("Running jobs")),
                    )
                    .child(self.note(
                        current.map_or_else(
                            || "No live status".into(),
                            |c| format!("{} now · peak {peak}", c.total()),
                        ),
                        cx,
                    )),
            )
            .child(legend)
            .child(chart)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.text("3 min ago"))
                    .child(self.text("Now")),
            )
    }

    fn machines_page(&self, cx: &Context<Self>) -> Div {
        let s = &self.state;
        let mut page = div().flex().flex_col().gap_4().w_full();
        if let Some(snapshot) = &s.snapshot {
            if let Some(local) = &snapshot.local {
                page = page.child(
                    self.card(cx)
                        .child(
                            div()
                                .text_xl()
                                .child(self.text(format!("{} · this machine", local.node_name))),
                        )
                        .child(self.note(local.host_triple.clone(), cx))
                        .child(self.note(
                            format!(
                                "Serving peers: {} / {} busy · Local compiles: {} / {}",
                                local.slots_busy,
                                local.slots_total,
                                s.counter("running_local"),
                                s.counter("local_slots")
                            ),
                            cx,
                        )),
                );
            }
            for (index, (info, status)) in snapshot.peers.iter().enumerate() {
                page = page.child(self.peer_card(snapshot, info, status.as_ref(), index, cx));
            }
            if snapshot.peers.is_empty() {
                page = page.child(
                    self.section("No remote machines yet", cx)
                        .child(self.note("Invite a trusted machine to add remote capacity.", cx)),
                );
            }
        } else {
            page = page.child(self.text("No live machine status available."));
        }
        if s.snapshot.as_ref().is_some_and(|snapshot| snapshot.in_farm) {
            page = page.child(
                self.section("Change farm", cx)
                    .child(self.button(
                        "join-farm",
                        "Join another farm…",
                        Action::JoinFarm,
                        !s.busy,
                        cx,
                    ))
                    .child(self.note(
                        "Stops being part of this farm and joins the one the code names. The node must be stopped first.",
                        cx,
                    )),
            );
        }
        page.child(self.note("Only connect machines you own and trust. Members execute each other's build-time code.", cx))
    }

    fn peer_card(
        &self,
        snapshot: &backend::Snapshot,
        info: &crabfarm::proto::PeerInfo,
        status: Option<&crabfarm::proto::Status>,
        index: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mut card = self.card(cx).child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.text(info.node_name.clone())),
        );
        if let Some(status) = status {
            let peer = snapshot.peer(info, Some(status));
            card = card
                .child(self.note(
                    format!(
                        "{} · {} / {} slots busy",
                        status.host_triple, status.slots_busy, status.slots_total
                    ),
                    cx,
                ))
                .child(self.text(if peer.failing {
                    "Job connections failing"
                } else if !peer.compatible {
                    "Compatibility limited in the Windows-first release"
                } else if !peer.accepting {
                    "Not accepting work"
                } else {
                    "Connected"
                }));
            let expanded = self.expanded_peers.contains(&info.node_id);
            card = card.child(self.button(
                format!("peer-details-{index}"),
                if expanded {
                    "Hide details"
                } else {
                    "Connection & toolchains"
                },
                Action::PeerDetails(info.node_id),
                true,
                cx,
            ));
            if expanded {
                let mut details = div()
                    .id(("peer-details-content", index))
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.detail(
                        "Job connection",
                        format!(
                            "{:?}",
                            crabfarm::node::Reach::from_code(
                                snapshot.counter(&format!("reach.{}", info.node_id.to_hex()))
                            )
                        ),
                        cx,
                    ));
                for (i, toolchain) in status.toolchains.iter().enumerate() {
                    details = details.child(self.note(
                        format!(
                            "{} · {}",
                            toolchain.release,
                            toolchain.commit_hash.chars().take(12).collect::<String>()
                        ),
                        cx,
                    ));
                    if let Some(targets) = status.targets.get(i) {
                        details = details
                            .children(targets.iter().map(|target| self.note(target.clone(), cx)));
                    }
                }
                if status.toolchains.is_empty() {
                    details = details.child(self.note("No toolchains reported.", cx));
                }
                card = card.child(details);
            }
        } else {
            let last_seen = time::OffsetDateTime::from_unix_timestamp(info.last_seen as i64)
                .map(|date| {
                    format!(
                        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
                        date.year(),
                        date.month() as u8,
                        date.day(),
                        date.hour(),
                        date.minute()
                    )
                })
                .unwrap_or_else(|_| "unknown".into());
            card = card.child(self.note(format!("Offline · last seen {last_seen}"), cx));
        }
        card.id(("peer", index)).into_any_element()
    }

    fn page(&self, cx: &Context<Self>) -> AnyElement {
        let enabled = !self.state.busy;
        match self.state.tab {
            Tab::Overview => self.overview_page(cx),
            Tab::Machines => self.machines_page(cx),
            Tab::Activity => self.activity_page(cx),
            Tab::Cache => self.cache_page(enabled, cx),
            Tab::Projects => self.routing_page(enabled, cx),
            Tab::Settings => self.settings_page(enabled, cx),
        }
        .into_any_element()
    }

    fn sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let s = &self.state;
        let mut navigation = div()
            .id("navigation")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1();
        for (i, tab) in Tab::ALL.into_iter().enumerate() {
            navigation = navigation.child(
                self.button(format!("tab-{i}"), tab.title(), Action::Tab(tab), true, cx)
                    .icon(tab_icon(tab))
                    .h(px(32.))
                    .w_full()
                    .ghost()
                    .flex_shrink_0()
                    .when(s.tab == tab, |b| {
                        b.bg(cx.theme().sidebar_accent)
                            .text_color(cx.theme().sidebar_accent_foreground)
                    }),
            );
        }
        let mut actions = div()
            .id("sidebar-actions")
            .test_support()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_2();
        let in_farm = s.snapshot.as_ref().is_some_and(|s| s.in_farm);
        let running = s.snapshot.as_ref().is_some_and(|s| s.running);
        if s.snapshot.is_some() && !in_farm {
            actions = actions.child(self.button(
                "setup",
                "Create / join farm…",
                Action::Setup,
                !s.busy,
                cx,
            ));
        }
        if in_farm && !running {
            actions = actions.child(self.button("start", "Start node", Action::Start, !s.busy, cx));
        }
        if running {
            actions = actions.child(self.button(
                "stop",
                "Stop node…",
                Action::Confirm(Confirmation::Stop),
                !s.busy,
                cx,
            ));
        }
        div()
            .id("sidebar")
            .test_support()
            .w(px(180.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .gap_4()
            .p_4()
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .bg(cx.theme().sidebar)
            .child(
                div().flex().flex_col().flex_shrink_0().gap_2().child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xc45122))
                        .child(self.text("crabfarm")),
                ),
            )
            .child(navigation)
            .child(actions)
            .into_any_element()
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let s = &self.state;
        let mut header = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .justify_between()
            .mb_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tab_icon(s.tab))
                    .child(self.text(s.tab.title())),
            );
        let empty_farm = s.overview().connected == 0;
        if s.tab == Tab::Machines || (s.tab == Tab::Overview && empty_farm) {
            header = header.child(
                self.button("invite", "Invite machines…", Action::Invite, true, cx)
                    .when(s.tab == Tab::Overview, |button| button.primary()),
            );
        }
        header
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.text_index.set(0);
        let s = &self.state;
        let sidebar = self.sidebar(cx);
        let header = self.header(cx);
        div()
            .track_focus(&self.text_focus)
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // SelectableText has no editor focus of its own. Give the
                    // selected page text a keyboard path to Kit Root's Copy action.
                    // Input editors use their own selection and keep their focus.
                    if gpui_kit::base::TextSelection::has_selection(window, cx) {
                        this.text_focus.focus(window, cx);
                    }
                }),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().muted)
            .text_color(cx.theme().foreground)
            .text_base()
            .child(
                div().flex().flex_1().min_h_0().child(sidebar).child(
                    div()
                        .id("page-scroll")
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .overflow_y_scroll()
                        .p_6()
                        .flex()
                        .items_start()
                        .justify_center()
                        .child(
                            div()
                                .id("page-content")
                                .test_support()
                                .w_full()
                                .max_w(px(880.))
                                .child(header)
                                .child(self.page(cx)),
                        ),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .flex_shrink_0()
                    .p_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id(concat!(
                                "build-version-v",
                                env!("CARGO_PKG_VERSION"),
                                "-",
                                env!("CRABFARM_BUILD_CHANNEL")
                            ))
                            .test_support()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.text(concat!(
                                "v",
                                env!("CARGO_PKG_VERSION"),
                                " · ",
                                env!("CRABFARM_BUILD_CHANNEL")
                            ))),
                    )
                    .child(
                        div()
                            .id("status-message")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(self.text(s.message.clone())),
                    ),
            )
            .when_some(s.dialog, |root, dialog| root.child(self.dialog(dialog, cx)))
    }
}
