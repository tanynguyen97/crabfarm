#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod backend;
#[cfg(test)]
mod headless_tests;
#[cfg(windows)]
mod minimize_to_tray;
mod model;
mod state;
#[cfg(windows)]
mod tray;

use backend::Request;
use gpui_kit::component::{
    ActiveTheme, Disableable, Theme, ThemeMode,
    button::*,
    input::{Input, InputState},
};
use gpui_kit::{prelude::*, *};
use model::{Tab, ThemeChoice};
use state::{Confirmation, Dialog, State};
use std::time::Duration;
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
enum Action {
    Tab(Tab),
    RequestSnapshot,
    Setup,
    Start,
    Confirm(Confirmation),
    Invite,
    Cache,
    Diagnostics,
    Theme(ThemeChoice),
    CloseDialog,
    Submit,
    GenerateInvite,
    RevealInvite,
    CopyInvite,
}

struct Dashboard {
    state: State,
    name: Entity<InputState>,
    join_code: Option<Entity<InputState>>,
    address: Entity<InputState>,
    _task: Option<Task<()>>,
    #[cfg(windows)]
    tray: Option<tray::Tray>,
}

impl Dashboard {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Machine name"));
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("desktop.tailnet:47070"));
        let handle = window.window_handle();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(100)).await;
                if handle
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| this.tick(window, cx))
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        #[cfg(windows)]
        let tray = tray::Tray::new(window, cx);
        Self {
            state: State::new(),
            name,
            join_code: None,
            address,
            _task: Some(task),
            #[cfg(windows)]
            tray,
        }
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if let Some(action) = self.tray.as_ref().and_then(|t| t.take_action()) {
            match action {
                tray::TrayAction::Open => tray::restore(window),
                tray::TrayAction::Quit => {
                    self.tray = None;
                    cx.quit();
                    return;
                }
            }
        }
        if self.state.dialog.is_none()
            && self.name.read(cx).value().is_empty()
            && let Some(snapshot) = &self.state.snapshot
        {
            let name = snapshot.settings.node_name.clone();
            self.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
        let system_dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let mode = if self.state.theme.is_dark(system_dark) {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        if cx.theme().mode != mode {
            Theme::change(mode, Some(window), cx);
        }
        if self.state.tick(window.is_window_active()) {
            cx.notify();
        }
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Tab(tab) => self.state.tab = tab,
            Action::Theme(theme) => self.state.theme = theme,
            Action::CloseDialog => {
                window.blur(cx);
                // Destroy the password input too: do not retain editor/undo history across dialogs.
                if let Some(input) = self.join_code.take() {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                self.state.close_dialog();
            }
            Action::Setup => {
                self.join_code = Some(cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("Leave empty to create a farm")
                        .masked(true)
                }));
                self.state.dialog = Some(Dialog::Setup);
                self.name.update(cx, |input, cx| input.focus(window, cx));
            }
            Action::Invite => {
                self.state.dialog = Some(Dialog::Invite);
                self.address.update(cx, |input, cx| input.focus(window, cx));
            }
            Action::Confirm(confirmation) => {
                window.blur(cx);
                self.state.dialog = Some(Dialog::Confirm(confirmation));
            }
            Action::RequestSnapshot => self.state.send(Request::Snapshot),
            Action::Start => self.state.send(Request::Start),
            Action::Cache => self.state.send(Request::Cache),
            Action::Diagnostics => self.state.send(Request::Diagnostics),
            Action::GenerateInvite => self
                .state
                .send(Request::Invite(self.address.read(cx).value().to_string())),
            Action::RevealInvite => self.state.reveal = !self.state.reveal,
            Action::CopyInvite => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.state.invite.to_string()))
            }
            Action::Submit => {
                if self.state.busy {
                    return;
                }
                match self.state.dialog {
                    Some(Dialog::Setup) => {
                        let code = Zeroizing::new(
                            self.join_code
                                .as_ref()
                                .map(|i| i.read(cx).value().to_string())
                                .unwrap_or_default(),
                        );
                        let name = self.name.read(cx).value().trim().to_string();
                        self.state.send(Request::Setup { name, code });
                    }
                    Some(Dialog::Confirm(confirmation)) => self.state.send(confirmation.request()),
                    _ => return,
                }
                self.act(Action::CloseDialog, window, cx);
            }
        }
        self.tick(window, cx);
        cx.notify();
    }

    fn button(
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

    fn card(&self, cx: &App) -> Div {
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

    fn page(&self, cx: &Context<Self>) -> AnyElement {
        let s = &self.state;
        let enabled = !s.busy;
        let mut page = div().flex().flex_col().gap_4().w_full();
        match s.tab {
            Tab::Overview => {
                let state = s.overview();
                let live = s.snapshot.as_ref().is_some_and(|s| s.local.is_some());
                let in_farm = s.snapshot.as_ref().is_some_and(|s| s.in_farm);
                let heading = if s.snapshot.is_none() {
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
                page = page.child(
                    self.card(cx)
                        .items_center()
                        .py_10()
                        .child(div().text_2xl().child(heading))
                        .child(if live {
                            format!("{} remote machines connected", state.connected)
                        } else if s.snapshot.is_none() {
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
                if state.attention {
                    page = page.child(self.button(
                        "attention",
                        "A job connection needs attention: Diagnostics",
                        Action::Tab(Tab::Diagnostics),
                        true,
                        cx,
                    ));
                }
            }
            Tab::Machines => {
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
                                        snapshot
                                            .counter(&format!("reach.{}", info.node_id.to_hex()))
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
                        page = page.child(card.id(("peer", index)));
                    }
                } else {
                    page = page.child("No live machine status available.");
                }
                page = page.child("Only connect machines you own and trust. Members execute each other's build-time code.");
            }
            Tab::Activity => {
                if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
                    page = page
                        .child("Node-wide counters since restart, not a project build history.")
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
            }
            Tab::Cache => {
                page = page.child(self.button(
                    "cache-refresh",
                    "Refresh disk usage",
                    Action::Cache,
                    enabled,
                    cx,
                ));
                page = page.child(if let Some(usage) = s.cache { format!("{:.2} GB · {} cached results", usage.bytes as f64 / 1_073_741_824.0, usage.entries) } else { "Refresh to inspect local disk usage.".into() })
                    .child(format!("{} cache hits since node restart", s.counter("cache_hit_local") + s.counter("cache_hit_farm")))
                    .child("Reuse requires matching compiler, arguments, inputs and paths. A cache miss is normal when those change.")
                    .child(self.button("cache-clear", "Clear this machine's cache…", Action::Confirm(Confirmation::ClearCache), enabled, cx));
            }
            Tab::Diagnostics => {
                page = page.child(self.button(
                    "diagnose",
                    "Run checks",
                    Action::Diagnostics,
                    enabled,
                    cx,
                ));
                if s.findings.is_empty() {
                    page = page.child("No checks have run yet.");
                }
                for finding in &s.findings {
                    let mut card = self
                        .card(cx)
                        .child(format!("{:?} · {}", finding.level, finding.text));
                    if let Some(hint) = &finding.hint {
                        card = card.child(hint.clone());
                    }
                    page = page.child(card);
                }
                page = page.child("For a secret-free report to share: crabfarm doctor --dump");
            }
            Tab::Settings => {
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
                page = page.child(div().text_xl().child("Appearance")).child("Theme").child(themes)
                    .child("System follows your operating system's appearance. Applies to this app session.")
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
                page = page
                    .child(
                        "Capacity settings are read-only. Edit config.toml and restart the node.",
                    )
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
                    .child("Project integration stays in the CLI: crabfarm enable")
                    .child("Quitting the companion leaves the independent node running.");
            }
        }
        page.into_any_element()
    }

    fn dialog(&self, cx: &Context<Self>) -> AnyElement {
        let Some(dialog) = self.state.dialog else {
            return div().into_any_element();
        };
        let enabled = !self.state.busy;
        let mut body = self
            .card(cx)
            .id("dialog-body")
            .test_support()
            .w(px(460.))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .shadow_lg();
        match dialog {
            Dialog::Setup => {
                body = body.child(div().text_xl().child("Set up farm"))
                    .child("Only join machines you own and trust. Members can execute build-time code on each other.")
                    .child("Machine name").child(Input::new(&self.name).id("machine-name").aria_label("Machine name").disabled(!enabled))
                    .child("Join code (leave empty to create a farm)");
                if let Some(input) = &self.join_code {
                    body = body.child(
                        Input::new(input)
                            .id("join-code")
                            .aria_label("Join code")
                            .disabled(!enabled),
                    );
                }
                body = body.child("Setup does not start the node or enable startup. Windows may ask for a private-network firewall exception when you start it.")
                    .child(self.button("setup-submit", "Create / join", Action::Submit, enabled, cx));
            }
            Dialog::Invite => {
                body = body
                    .child(div().text_xl().child("Invite a trusted machine"))
                    .child("Reachable host:port")
                    .child(
                        Input::new(&self.address)
                            .id("invite-address")
                            .aria_label("Reachable host:port")
                            .disabled(!enabled),
                    )
                    .child(self.button(
                        "invite-generate",
                        "Create single-use code",
                        Action::GenerateInvite,
                        enabled,
                        cx,
                    ));
                if !self.state.invite.is_empty() {
                    // Generated codes never enter the text editor or its undo/clipboard history.
                    body = body.child(if self.state.reveal { self.state.invite.to_string() } else { "••••••••••••••••••••••••".into() })
                        .child(self.button("invite-reveal", if self.state.reveal { "Hide code" } else { "Reveal code" }, Action::RevealInvite, true, cx))
                        .child(self.button("invite-copy", "Copy code", Action::CopyInvite, true, cx))
                        .child("Single use, expires after 10 minutes. Copying places it on your system clipboard.");
                }
            }
            Dialog::Confirm(confirmation) => {
                body = body
                    .child(div().text_xl().child("Confirm local change"))
                    .child(confirmation.message())
                    .child(self.button("confirm", "Confirm", Action::Submit, enabled, cx));
            }
        }
        body = body.child(self.button(
            "dialog-cancel",
            "Cancel / close",
            Action::CloseDialog,
            true,
            cx,
        ));
        div()
            .id("dialog-overlay")
            .test_support()
            .absolute()
            .inset_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .bg(rgba(0x00000066))
            .occlude()
            .child(body)
            .into_any_element()
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.state;
        let mut navigation = div()
            .id("navigation")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_2();
        for (i, tab) in Tab::ALL.into_iter().enumerate() {
            navigation = navigation.child(
                self.button(format!("tab-{i}"), tab.title(), Action::Tab(tab), true, cx)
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
        let sidebar = div()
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
            .child(actions);
        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .mb_6()
            .child(div().text_3xl().child(s.tab.title()));
        if matches!(s.tab, Tab::Overview | Tab::Machines) {
            let enabled = !s.busy
                && s.snapshot
                    .as_ref()
                    .is_some_and(|s| s.can_invite && s.running);
            header =
                header.child(self.button("invite", "Invite machine…", Action::Invite, enabled, cx));
        }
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
                    .p_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(if s.busy {
                        "Working…".into()
                    } else {
                        s.message.clone()
                    }),
            )
            .when(s.dialog.is_some(), |root| root.child(self.dialog(cx)))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1080.), px(760.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(640.), px(520.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("crabfarm".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    Theme::sync_system_appearance(Some(window), cx);
                    cx.new(|cx| Dashboard::new(window, cx))
                },
            )
            .expect("open crabfarm window");
        });
}
