//! Dashboard presentation and tab composition; no worker or OS operations.
use super::{Action, Dashboard};
use crate::{
    backend,
    model::{Tab, ThemeChoice},
    state::Confirmation,
};
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme, Disableable, button::*};
use gpui_kit::{prelude::*, *};

impl Dashboard {
    fn routing_page(&self, enabled: bool, cx: &Context<Self>) -> Div {
        let mut page = div().flex().flex_col().gap_4().w_full()
            .child(div().text_xl().child("1 · Install the Cargo dispatcher"))
            .child("Opt-in machine setup. Keeps Rustup's Cargo intact. Restart terminals and this app after changing PATH.")
            .child(self.button("route-install", "Install dispatcher…", Action::Confirm(Confirmation::RouteInstall(true)), enabled, cx))
            .child(div().text_xl().child("2 · Enable a repository and its worktrees"))
            .child(Input::new(&self.project).id("route-project").aria_label("Repository or worktree directory").disabled(!enabled))
            .child(self.button("route-enable", "Enable repository…", Action::RouteEnable(true), enabled, cx))
            .child(div().text_xl().child("3 · Check routing"))
            .child(self.button("route-check", "Check selected repository", Action::RouteCheck, enabled, cx));
        if let Some(status) = &self.state.routing {
            page = page.child(self.card(cx).child(status.summary()).child(format!(
                "Checked Git common directory: {}", status.common_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "No Git repository found at the checked path".into())
            )).child(format!(
                "Dispatcher installed: {} · First on this app's PATH: {} · Repository enabled: {}",
                status.installed, status.on_path, status.registered
            )));
        }
        page.child("Checks are on demand and use this app's PATH. Shell aliases/functions and IDEs using an absolute Cargo path can bypass the dispatcher. Run crabfarm route status in the terminal an agent uses to verify it there.")
            .child("Plain cargo build/check/test/clippy use the farm only in enabled repositories. CRABFARM_ROUTE=off bypasses routing for one process.")
            .child(self.button("route-disable", "Disable repository…", Action::RouteEnable(false), enabled, cx))
            .child(self.button("route-uninstall", "Remove dispatcher…", Action::Confirm(Confirmation::RouteInstall(false)), enabled, cx))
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
            .p_6()
            .w_full()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
    }

    fn activity_page(&self, cx: &Context<Self>) -> Div {
        let s = &self.state;
        let mut page = div().flex().flex_col().gap_4().w_full();
        page = page.child(div().text_xl().child("Recent jobs"));
        match s
            .snapshot
            .as_ref()
            .filter(|snapshot| snapshot.local.is_some())
            .and_then(|snapshot| snapshot.jobs.as_ref())
        {
            Some(jobs) if jobs.is_empty() => {
                page = page.child("No jobs retained from the last seven days.");
            }
            Some(jobs) => {
                page = page.child("Last seven days, up to 10,000 jobs, newest first. Only jobs submitted through this node are shown.");
                let pages = jobs.len().div_ceil(100);
                let index = self.activity_page.min(pages.saturating_sub(1));
                page = page.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(self.button(
                            "jobs-newer",
                            "Newer",
                            Action::ActivityPage(index.saturating_sub(1)),
                            index > 0,
                            cx,
                        ))
                        .child(format!(
                            "Page {} of {pages} · {} jobs",
                            index + 1,
                            jobs.len()
                        ))
                        .child(self.button(
                            "jobs-older",
                            "Older",
                            Action::ActivityPage(index + 1),
                            index + 1 < pages,
                            cx,
                        )),
                );
                for job in jobs.iter().skip(index * 100).take(100) {
                    let destination = match job.destination {
                        Some(crabfarm::proto::JobDestination::Local) => {
                            "Local · this machine".to_string()
                        }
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
                        Some(crabfarm::proto::JobDestination::Cache) => {
                            "Cache · reused result".to_string()
                        }
                        None => "Awaiting delegation".to_string(),
                    };
                    let seconds = job.started_unix_ms / 1000;
                    let time = time::OffsetDateTime::from_unix_timestamp(seconds as i64)
                        .map(|date| {
                            format!(
                                "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
                                date.year(),
                                date.month() as u8,
                                date.day(),
                                date.hour(),
                                date.minute(),
                                date.second()
                            )
                        })
                        .unwrap_or_else(|_| "Unknown time".into());
                    let mut row = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_3()
                        .border_b_1()
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .child(job.crate_name.clone()),
                        )
                        .child(format!(
                            "{destination} · {:?} · {time} · {:.2}s",
                            job.state,
                            job.elapsed_ms as f64 / 1000.0
                        ));
                    if let Some(reason) = job.local_reason {
                        row = row.child(format!("Local reason: {reason:?}"));
                    }
                    page = page.child(row);
                }
            }
            None => {
                page = page
                    .child("No live job history available. A node update/restart may be required.")
            }
        }
        if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
            page = page
                .child(div().mt_4().text_xl().child("Summary since node restart"))
                .child(
                    div()
                        .text_2xl()
                        .child(format!("{} remote jobs completed", s.counter("remote_ok"))),
                )
                .child(format!(
                    "{} remote failures/retries",
                    s.counter("remote_failed") + s.counter("remote_exit_nonzero")
                ))
                .child(div().text_xl().child("Why work stayed local"));
            if let Some(snapshot) = &s.snapshot {
                for (key, count) in &snapshot.counters {
                    if let Some(reason) = key.strip_prefix("local.") {
                        page = page.child(format!("{reason}: {count}"));
                    }
                }
            }
            page = page.child("Linking, build scripts, and incremental compilation normally stay local. Safety fallbacks preserve local-build correctness.");
        } else {
            page = page.child("No live counters available.");
        }
        page
    }

    fn cache_page(&self, enabled: bool, cx: &Context<Self>) -> Div {
        let s = &self.state;
        div().flex().flex_col().gap_4().w_full()
            .child(self.button("cache-refresh", "Refresh disk usage", Action::Cache, enabled, cx))
            .child(if let Some(usage) = s.cache { format!("{:.2} GB · {} cached results", usage.bytes as f64 / 1_073_741_824.0, usage.entries) } else { "Refresh to inspect local disk usage.".into() })
            .child(format!("{} cache hits since node restart", s.counter("cache_hit_local") + s.counter("cache_hit_farm")))
            .child("Reuse requires matching compiler, arguments, inputs and paths. A cache miss is normal when those change.")
            .child(self.button("cache-clear", "Clear this machine's cache…", Action::Confirm(Confirmation::ClearCache), enabled, cx))
    }

    fn diagnostics_page(&self, enabled: bool, cx: &Context<Self>) -> Div {
        let mut page = div().flex().flex_col().gap_4().w_full().child(self.button(
            "diagnose",
            "Run checks",
            Action::Diagnostics,
            enabled,
            cx,
        ));
        if self.state.findings.is_empty() {
            page = page.child("No checks have run yet.");
        }
        for finding in &self.state.findings {
            let mut card = self
                .card(cx)
                .child(format!("{:?} · {}", finding.level, finding.text));
            if let Some(hint) = &finding.hint {
                card = card.child(hint.clone());
            }
            page = page.child(card);
        }
        page.child("For a secret-free report to share: crabfarm doctor --dump")
    }

    fn settings_page(&self, enabled: bool, cx: &Context<Self>) -> Div {
        let s = &self.state;
        let startup_available = s.snapshot.as_ref().is_some_and(|s| s.autostart.is_some());
        let mut themes = div().flex().gap_3();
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
        let mut page = div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .child(div().text_xl().child("Appearance"))
            .child("Theme")
            .child(themes)
            .child(
                "System follows your operating system's appearance. Applies to this app session.",
            )
            .child(div().mt_4().text_xl().child("Node configuration"));
        if let Some(snapshot) = &s.snapshot {
            page = page
                .child(format!("Machine: {}", snapshot.settings.node_name))
                .child(format!(
                    "Serving slots: {} · Local slots: {}",
                    snapshot.settings.slots, snapshot.settings.local_slots
                ))
                .child(format!(
                    "Accept remote jobs: {}",
                    snapshot.settings.accept_remote_jobs
                ))
                .child(format!(
                    "Prefer remote: {}",
                    snapshot.settings.prefer_remote
                ))
                .child(format!(
                    "Startup at sign-in: {}",
                    match snapshot.autostart {
                        Some(true) => "enabled",
                        Some(false) => "disabled",
                        None => "unavailable",
                    }
                ));
        }
        page.child("Capacity settings are read-only. Edit config.toml and restart the node.")
            .child(self.button(
                "startup-enable",
                "Enable node startup at sign-in…",
                Action::Confirm(Confirmation::Startup(true)),
                enabled && startup_available,
                cx,
            ))
            .child(self.button(
                "startup-disable",
                "Disable node startup at sign-in…",
                Action::Confirm(Confirmation::Startup(false)),
                enabled && startup_available,
                cx,
            ))
            .child(self.button(
                "routing-settings",
                "Set up Cargo routing",
                Action::Tab(Tab::Projects),
                true,
                cx,
            ))
            .child("Quitting the companion leaves the independent node running.")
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
                .items_center()
                .py_10()
                .child(div().text_2xl().child(heading))
                .child(if live {
                    format!("{} remote machines connected", state.connected)
                } else if self.state.snapshot.is_none() {
                    "Refresh status or check Diagnostics.".into()
                } else if !in_farm {
                    "Set up a farm before starting the node.".into()
                } else {
                    "Start the node or check Diagnostics.".into()
                })
                .child(div().mt_6().text_sm().child("REMOTE CAPACITY"))
                .child(div().text_3xl().child(if live {
                    format!("{} slots available", state.slots)
                } else {
                    "No live capacity available".into()
                }))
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
            page = page.child(self.button(
                "attention",
                "A job connection needs attention: Diagnostics",
                Action::Tab(Tab::Diagnostics),
                true,
                cx,
            ));
        }
        page.child(self.button(
            "routing-overview",
            "Next: set up and check Cargo routing",
            Action::Tab(Tab::Projects),
            true,
            cx,
        ))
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
            .h(px(120.))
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
                                .h(px(116. * count as f32 / peak as f32))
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
        let mut legend = div().flex().flex_wrap().gap_3().text_sm();
        for (label, count, color) in [
            ("Local", current.map(|c| c.local), colors[0]),
            ("Delegated", current.map(|c| c.remote), colors[1]),
            ("Serving peers", current.map(|c| c.serving), colors[2]),
        ] {
            legend = legend.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(8.)).rounded_full().bg(color))
                    .child(format!(
                        "{label}: {}",
                        count.map_or_else(|| "—".into(), |c| c.to_string())
                    )),
            );
        }
        self.card(cx)
            .child(div().flex().flex_wrap().justify_between().gap_2()
                .child(div().text_xl().child("Running jobs"))
                .child(div().text_2xl().child(current.map_or_else(|| "Unavailable".into(), |c| format!("{} now", c.total())))))
            .child(legend)
            .child(div().text_sm().child(format!("Concurrent jobs · chart maximum {peak}")))
            .child(chart)
            .child(div().flex().justify_between().text_sm().child("3 minutes ago").child("Now"))
            .child(div().text_sm().child(if current.is_some() {
                "Updates every 3 seconds while focused. Gaps mean no sample; short jobs may fall between samples."
            } else {
                "Waiting for live node status. No job counts are available."
            }))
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
                                .child(format!("{} · this machine", local.node_name)),
                        )
                        .child(local.host_triple.clone())
                        .child(format!(
                            "Serving peers: {} / {} busy · Local compiles: {} / {}",
                            local.slots_busy,
                            local.slots_total,
                            s.counter("running_local"),
                            s.counter("local_slots")
                        )),
                );
            }
            for (index, (info, status)) in snapshot.peers.iter().enumerate() {
                page = page.child(self.peer_card(snapshot, info, status.as_ref(), index, cx));
            }
        } else {
            page = page.child("No live machine status available.");
        }
        page.child("Only connect machines you own and trust. Members execute each other's build-time code.")
    }

    fn peer_card(
        &self,
        snapshot: &backend::Snapshot,
        info: &crabfarm::proto::PeerInfo,
        status: Option<&crabfarm::proto::Status>,
        index: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mut card = self
            .card(cx)
            .child(div().text_xl().child(info.node_name.clone()));
        if let Some(status) = status {
            let peer = snapshot.peer(info, Some(status));
            card = card
                .child(status.host_triple.clone())
                .child(format!(
                    "{} / {} serving slots busy",
                    status.slots_busy, status.slots_total
                ))
                .child(if peer.failing {
                    "Job connections failing"
                } else if !peer.compatible {
                    "Compatibility limited in the Windows-first release"
                } else if !peer.accepting {
                    "Not accepting work"
                } else {
                    "Connected"
                })
                .child(format!(
                    "Job connection: {:?}",
                    crabfarm::node::Reach::from_code(
                        snapshot.counter(&format!("reach.{}", info.node_id.to_hex()))
                    )
                ))
                .child(div().mt_3().child("Toolchains and targets"));
            for (i, toolchain) in status.toolchains.iter().enumerate() {
                card = card.child(format!(
                    "{} · {}",
                    toolchain.release,
                    toolchain.commit_hash.chars().take(12).collect::<String>()
                ));
                if let Some(targets) = status.targets.get(i) {
                    card = card.children(targets.iter().cloned());
                }
            }
        } else {
            card = card.child(format!(
                "Offline · last seen at Unix second {}",
                info.last_seen
            ));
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
            Tab::Diagnostics => self.diagnostics_page(enabled, cx),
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
                    .h(px(32.))
                    .flex_shrink_0()
                    .when(s.tab == tab, |b| b.primary()),
            );
        }
        let mut actions = div()
            .id("sidebar-actions")
            .test_support()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_3()
            .child(self.button(
                "refresh",
                "Refresh status",
                Action::RequestSnapshot,
                !s.busy,
                cx,
            ));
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
            .w(px(205.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .gap_4()
            .p_5()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap_2()
                    .child(div().text_3xl().text_color(rgb(0xc45122)).child("crabfarm"))
                    .child(div().text_xs().child("YOUR BUILD FARM")),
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
            .justify_between()
            .mb_6()
            .child(div().text_3xl().child(s.tab.title()));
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
        let s = &self.state;
        let sidebar = self.sidebar(cx);
        let header = self.header(cx);
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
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
                            .child(concat!(
                                "v",
                                env!("CARGO_PKG_VERSION"),
                                " · ",
                                env!("CRABFARM_BUILD_CHANNEL")
                            )),
                    )
                    .child(div().flex_1().min_w_0().child(s.message.clone())),
            )
            .when_some(s.dialog, |root, dialog| root.child(self.dialog(dialog, cx)))
    }
}
