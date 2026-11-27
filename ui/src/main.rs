#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod backend;
#[cfg(windows)]
mod minimize_to_tray;
mod model;

use backend::{Reply, Request, Snapshot};
use eframe::egui::{self, Color32, RichText};
use model::Tab;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

const ORANGE: Color32 = Color32::from_rgb(196, 81, 34);

enum Dialog {
    Setup,
    Invite,
    Confirm(Confirmation),
}
#[derive(Clone, Copy)]
enum Confirmation {
    Stop,
    ClearCache,
    Startup(bool),
}

struct App {
    tab: Tab,
    snapshot: Option<Box<Snapshot>>,
    cache: Option<crabfarm::ccache::DiskUsage>,
    findings: Vec<crabfarm::doctor::Finding>,
    sender: SyncSender<Request>,
    receiver: Receiver<Result<Reply, ()>>,
    busy: bool,
    last_poll: Instant,
    message: String,
    dialog: Option<Dialog>,
    name: String,
    join_code: Zeroizing<String>,
    address: String,
    invite: Zeroizing<String>,
    invite_expires: Option<Instant>,
    reveal: bool,
    #[cfg(windows)]
    tray: Option<tray_icon::TrayIcon>,
    #[cfg(windows)]
    tray_quitting: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (sender, requests) = mpsc::sync_channel(1);
        let (results, receiver) = mpsc::channel();
        let context = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            while let Ok(request) = requests.recv() {
                // Do not expose arbitrary backend errors: they can contain paths or secrets.
                if results
                    .send(backend::execute(request).map_err(|_| ()))
                    .is_err()
                {
                    break;
                }
                context.request_repaint();
            }
        });
        #[cfg(windows)]
        let (tray, tray_quitting) = create_tray(cc.egui_ctx.clone());
        #[cfg(windows)]
        if tray.is_some() {
            minimize_to_tray::install(cc);
        }
        let mut app = Self {
            tab: Tab::Overview,
            snapshot: None,
            cache: None,
            findings: vec![],
            sender,
            receiver,
            busy: false,
            last_poll: Instant::now(),
            message: String::new(),
            dialog: None,
            name: String::new(),
            join_code: Zeroizing::new(String::new()),
            address: String::new(),
            invite: Zeroizing::new(String::new()),
            invite_expires: None,
            reveal: false,
            #[cfg(windows)]
            tray,
            #[cfg(windows)]
            tray_quitting,
        };
        app.send(Request::Snapshot);
        app
    }

    fn send(&mut self, request: Request) {
        if self.busy {
            return;
        }
        if self.sender.try_send(request).is_ok() {
            self.busy = true;
        }
    }

    fn receive(&mut self) {
        while let Ok(reply) = self.receiver.try_recv() {
            self.busy = false;
            self.last_poll = Instant::now();
            match reply {
                Ok(Reply::Snapshot(s)) => {
                    if self.name.is_empty() {
                        self.name = s.settings.node_name.clone();
                    }
                    self.snapshot = Some(s);
                }
                Ok(Reply::Cache(usage)) => self.cache = Some(usage),
                Ok(Reply::Diagnostics(findings)) => self.findings = findings,
                Ok(Reply::Invite(code)) => {
                    if matches!(self.dialog, Some(Dialog::Invite)) {
                        self.invite = code;
                        self.invite_expires = Some(Instant::now() + Duration::from_secs(600));
                        self.reveal = false;
                    }
                }
                Ok(Reply::Done(message)) => {
                    self.message = message.into();
                    self.cache = None;
                    self.send(Request::Snapshot);
                }
                Err(()) => {
                    self.snapshot = None;
                    self.message =
                        "Operation failed. Run crabfarm doctor for setup details.".into();
                }
            }
        }
    }

    fn counter(&self, name: &str) -> u64 {
        self.snapshot.as_ref().map_or(0, |s| s.counter(name))
    }

    fn overview(&mut self, ui: &mut egui::Ui) {
        let live = self.snapshot.as_ref().is_some_and(|s| s.local.is_some());
        let peers: Vec<_> = self
            .snapshot
            .as_ref()
            .map(|s| s.peers.iter().map(|(i, p)| s.peer(i, p.as_ref())).collect())
            .unwrap_or_default();
        let state = model::overview(&peers, live);
        let in_farm = self.snapshot.as_ref().is_some_and(|s| s.in_farm);
        egui::Frame::group(ui.style())
            .inner_margin(28.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    ui.heading(if !in_farm {
                        "Create or join your farm"
                    } else if !live {
                        "Your node is not connected"
                    } else if state.ready {
                        "Your farm is ready"
                    } else {
                        "Waiting for remote capacity"
                    });
                    ui.add_space(8.0);
                    ui.label(if live {
                        format!("{} remote machines connected", state.connected)
                    } else {
                        "Start the node or check Diagnostics.".into()
                    });
                    ui.add_space(24.0);
                    ui.label("REMOTE CAPACITY");
                    ui.label(
                        RichText::new(if live {
                            format!("{} slots available", state.slots)
                        } else {
                            "No live capacity available".into()
                        })
                        .size(28.0),
                    );
                    ui.add_space(18.0);
                    if ui.button("View machines").clicked() {
                        self.tab = Tab::Machines;
                    }
                    ui.add_space(12.0);
                });
            });
        if state.attention {
            ui.add_space(16.0);
            if ui
                .button("A job connection needs attention → Diagnostics")
                .clicked()
            {
                self.tab = Tab::Diagnostics;
            }
        }
    }

    fn machines(&self, ui: &mut egui::Ui) {
        let Some(s) = &self.snapshot else {
            ui.label("No live machine status available.");
            return;
        };
        if let Some(local) = &s.local {
            ui.heading(format!("{} · this machine", local.node_name));
            ui.label(&local.host_triple);
            ui.label(format!(
                "Serving peers: {} / {} busy · Local compiles: {} / {}",
                local.slots_busy,
                local.slots_total,
                s.counter("running_local"),
                s.counter("local_slots")
            ));
        }
        for (info, status) in &s.peers {
            ui.add_space(12.0);
            egui::Frame::group(ui.style())
                .inner_margin(20.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.heading(&info.node_name);
                    if let Some(status) = status {
                        let peer = s.peer(info, Some(status));
                        ui.label(&status.host_triple);
                        ui.label(format!(
                            "{} / {} serving slots busy",
                            status.slots_busy, status.slots_total
                        ));
                        ui.label(if peer.failing {
                            "Job connections failing"
                        } else if !peer.compatible {
                            "Compatibility limited in the Windows-first release"
                        } else if !peer.accepting {
                            "Not accepting work"
                        } else {
                            "Connected"
                        });
                        let reach = crabfarm::node::Reach::from_code(
                            s.counter(&format!("reach.{}", info.node_id.to_hex())),
                        );
                        ui.label(format!("Job connection: {reach:?}"));
                        ui.collapsing("Toolchains and targets", |ui| {
                            for (index, toolchain) in status.toolchains.iter().enumerate() {
                                ui.monospace(format!(
                                    "{} · {}",
                                    toolchain.release,
                                    toolchain.commit_hash.chars().take(12).collect::<String>()
                                ));
                                if let Some(targets) = status.targets.get(index) {
                                    for target in targets {
                                        ui.label(target);
                                    }
                                }
                            }
                        });
                    } else {
                        ui.label(format!(
                            "Offline · last seen at Unix second {}",
                            info.last_seen
                        ));
                    }
                });
        }
        ui.add_space(16.0);
        ui.label("Only connect machines you own and trust. Members execute each other's build-time code.");
    }

    fn activity(&self, ui: &mut egui::Ui) {
        if !self.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
            ui.label("No live counters available.");
            return;
        }
        ui.label("Node-wide counters since restart, not a project build history.");
        ui.add_space(16.0);
        ui.heading(format!(
            "{} remote jobs completed",
            self.counter("remote_ok")
        ));
        ui.label(format!(
            "{} remote failures/retries",
            self.counter("remote_failed") + self.counter("remote_exit_nonzero")
        ));
        ui.add_space(16.0);
        ui.heading("Why work stayed local");
        if let Some(s) = &self.snapshot {
            for (key, count) in &s.counters {
                if let Some(reason) = key.strip_prefix("local.") {
                    ui.label(format!("{reason}: {count}"));
                }
            }
        }
        ui.add_space(12.0);
        ui.label("Linking, build scripts, and incremental compilation normally stay local. Safety fallbacks preserve local-build correctness.");
    }

    fn cache(&mut self, ui: &mut egui::Ui) {
        if ui.button("Refresh disk usage").clicked() {
            self.send(Request::Cache);
        }
        if let Some(usage) = self.cache {
            ui.heading(format!(
                "{:.2} GB · {} cached results",
                usage.bytes as f64 / 1_073_741_824.0,
                usage.entries
            ));
        } else {
            ui.label("Refresh to inspect local disk usage.");
        }
        ui.label(format!(
            "{} cache hits since node restart",
            self.counter("cache_hit_local") + self.counter("cache_hit_farm")
        ));
        ui.label("Reuse requires matching compiler, arguments, inputs and paths. A cache miss is normal when those change.");
        ui.add_space(20.0);
        if ui.button("Clear this machine's cache…").clicked() {
            self.dialog = Some(Dialog::Confirm(Confirmation::ClearCache));
        }
    }

    fn diagnostics(&mut self, ui: &mut egui::Ui) {
        if ui.button("Run checks").clicked() {
            self.send(Request::Diagnostics);
        }
        if self.findings.is_empty() {
            ui.label("No checks have run yet.");
        }
        for finding in &self.findings {
            ui.add_space(12.0);
            ui.strong(format!("{:?} · {}", finding.level, finding.text));
            if let Some(hint) = &finding.hint {
                ui.label(hint);
            }
        }
        ui.add_space(20.0);
        ui.label("For a secret-free report to share:");
        ui.monospace("crabfarm doctor --dump");
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Appearance");
        ui.label("Theme");
        let mut theme = ui.ctx().options(|options| options.theme_preference);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut theme, egui::ThemePreference::System, "System");
            ui.selectable_value(&mut theme, egui::ThemePreference::Light, "Light");
            ui.selectable_value(&mut theme, egui::ThemePreference::Dark, "Dark");
        });
        ui.ctx().set_theme(theme);
        ui.small("System follows your operating system's appearance. Applies to this app session.");
        ui.add_space(20.0);
        ui.separator();
        ui.heading("Node configuration");
        if let Some(s) = &self.snapshot {
            ui.label(format!("Machine: {}", s.settings.node_name));
            ui.label(format!(
                "Serving slots: {} · Local slots: {}",
                s.settings.slots, s.settings.local_slots
            ));
            ui.label(format!(
                "Accept remote jobs: {}",
                s.settings.accept_remote_jobs
            ));
            ui.label(format!("Prefer remote: {}", s.settings.prefer_remote));
            ui.label(format!(
                "Startup at sign-in: {}",
                match s.autostart {
                    Some(true) => "enabled",
                    Some(false) => "disabled",
                    None => "unavailable",
                }
            ));
        }
        ui.label("Capacity settings are read-only. Edit config.toml and restart the node.");
        ui.add_space(20.0);
        if ui.button("Enable node startup at sign-in…").clicked() {
            self.dialog = Some(Dialog::Confirm(Confirmation::Startup(true)));
        }
        if ui.button("Disable node startup at sign-in…").clicked() {
            self.dialog = Some(Dialog::Confirm(Confirmation::Startup(false)));
        }
        ui.add_space(20.0);
        ui.label("Project integration stays in the CLI:");
        ui.monospace("crabfarm enable");
        ui.label("Quitting the companion leaves the independent node running.");
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let mut open = true;
        let mut close = false;
        let title = match dialog {
            Dialog::Setup => "Set up farm",
            Dialog::Invite => "Invite a trusted machine",
            Dialog::Confirm(_) => "Confirm local change",
        };
        egui::Window::new(title).anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.add_enabled_ui(!self.busy, |ui| match dialog {
                Dialog::Setup => {
                    ui.label("Only join machines you own and trust. Members can execute build-time code on each other.");
                    ui.label("Machine name"); ui.text_edit_singleline(&mut self.name);
                    ui.label("Join code (leave empty to create a farm)");
                    ui.add(egui::TextEdit::singleline(&mut *self.join_code).password(true));
                    ui.label("Setup does not start the node or enable startup. Windows may ask for a private-network firewall exception when you start it.");
                    if ui.button("Create / join").clicked() {
                        let code = Zeroizing::new(std::mem::take(&mut *self.join_code));
                        self.send(Request::Setup { name: self.name.trim().into(), code }); close = true;
                    }
                }
                Dialog::Invite => {
                    ui.label("Reachable host:port, such as desktop.tailnet:47070"); ui.text_edit_singleline(&mut self.address);
                    if ui.button("Create single-use code").clicked() { self.send(Request::Invite(self.address.trim().into())); }
                    if !self.invite.is_empty() {
                        ui.checkbox(&mut self.reveal, "Reveal code");
                        ui.add(egui::TextEdit::singleline(&mut *self.invite).password(!self.reveal).interactive(false).desired_width(380.0));
                        if ui.button("Copy code").clicked() { ctx.copy_text(self.invite.to_string()); }
                        ui.label("Single use, expires after 10 minutes. Copying places it on your system clipboard.");
                    }
                }
                Dialog::Confirm(confirmation) => {
                    ui.label(match confirmation { Confirmation::Stop => "Stop this node? Active work may fall back locally.", Confirmation::ClearCache => "Delete cached compile results on this machine? Other machines are unaffected.", Confirmation::Startup(true) => "Install per-user node startup at sign-in? This also starts the node now.", Confirmation::Startup(false) => "Remove the per-user node startup entry?" });
                    if ui.button("Confirm").clicked() {
                        self.send(match confirmation { Confirmation::Stop => Request::Stop, Confirmation::ClearCache => Request::ClearCache, Confirmation::Startup(on) => Request::Startup(on) }); close = true;
                    }
                }
            });
            if ui.button("Cancel / close").clicked() { close = true; }
        });
        if open && !close {
            self.dialog = Some(dialog);
        } else {
            self.join_code.zeroize();
            self.invite.zeroize();
            self.reveal = false;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.receive();
        if self
            .invite_expires
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.invite.zeroize();
            self.invite_expires = None;
            self.reveal = false;
        }
        #[cfg(windows)]
        {
            let quitting = self
                .tray_quitting
                .load(std::sync::atomic::Ordering::Relaxed);
            if quitting {
                self.tray = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if !quitting && self.tray.is_some() && ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }
        if !self.busy
            && self.last_poll.elapsed() >= Duration::from_secs(3)
            && ctx.input(|i| i.viewport().focused.unwrap_or(true))
        {
            self.send(Request::Snapshot);
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::SidePanel::left("navigation")
            .exact_width(205.0)
            .frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(20.0))
            .show(ctx, |ui| {
                ui.add_space(25.0);
                ui.label(RichText::new("crabfarm").size(28.0).color(ORANGE));
                ui.small("YOUR BUILD FARM");
                ui.add_space(30.0);
                for tab in Tab::ALL {
                    if ui.selectable_label(self.tab == tab, tab.title()).clicked() {
                        self.tab = tab;
                    }
                    ui.add_space(9.0);
                }
                ui.separator();
                ui.add_enabled_ui(!self.busy, |ui| {
                    if ui.button("Refresh status").clicked() {
                        self.send(Request::Snapshot);
                    }
                    let in_farm = self.snapshot.as_ref().is_some_and(|s| s.in_farm);
                    let running = self.snapshot.as_ref().is_some_and(|s| s.running);
                    if !in_farm && ui.button("Create / join farm…").clicked() {
                        self.dialog = Some(Dialog::Setup);
                    }
                    if in_farm && !running && ui.button("Start node").clicked() {
                        self.send(Request::Start);
                    }
                    if running && ui.button("Stop node…").clicked() {
                        self.dialog = Some(Dialog::Confirm(Confirmation::Stop));
                    }
                });
            });
        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(12.0))
            .show(ctx, |ui| {
                if self.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Working…");
                    });
                } else {
                    ui.label(&self.message);
                }
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(24.0))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(12.0, 10.0);
                ui.spacing_mut().button_padding = egui::vec2(14.0, 9.0);
                ui.vertical_centered(|ui| {
                    let width = ui.available_width().min(880.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, ui.available_height()),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.heading(RichText::new(self.tab.title()).size(30.0));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if matches!(self.tab, Tab::Overview | Tab::Machines) {
                                            let enabled = !self.busy
                                                && self
                                                    .snapshot
                                                    .as_ref()
                                                    .is_some_and(|s| s.can_invite && s.running);
                                            if ui
                                                .add_enabled(
                                                    enabled,
                                                    egui::Button::new("Invite machine…"),
                                                )
                                                .clicked()
                                            {
                                                self.dialog = Some(Dialog::Invite);
                                            }
                                        }
                                    },
                                );
                            });
                            ui.add_space(25.0);
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add_enabled_ui(!self.busy, |ui| match self.tab {
                                    Tab::Overview => self.overview(ui),
                                    Tab::Machines => self.machines(ui),
                                    Tab::Activity => self.activity(ui),
                                    Tab::Cache => self.cache(ui),
                                    Tab::Diagnostics => self.diagnostics(ui),
                                    Tab::Settings => self.settings(ui),
                                });
                            });
                        },
                    );
                });
            });
        self.dialogs(ctx);
    }
}

#[cfg(windows)]
fn create_tray(
    ctx: egui::Context,
) -> (
    Option<tray_icon::TrayIcon>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use tray_icon::menu::{Menu, MenuItem};
    let open = MenuItem::new("Open crabfarm", true, None);
    let quit = MenuItem::new("Quit app (keep node running)", true, None);
    let quitting = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let quit_requested = quitting.clone();
    let open_id = open.id().clone();
    let quit_id = quit.id().clone();
    // Hidden windows do not reliably render frames. Dispatch viewport commands
    // from the event callback itself, which also wakes eframe's event loop.
    tray_icon::menu::MenuEvent::set_event_handler(Some(
        move |event: tray_icon::menu::MenuEvent| {
            if event.id == open_id {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            } else if event.id == quit_id {
                quit_requested.store(true, std::sync::atomic::Ordering::Relaxed);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint();
        },
    ));
    let menu = Menu::new();
    let tray = (|| {
        menu.append(&open).ok()?;
        menu.append(&quit).ok()?;
        let icon =
            tray_icon::Icon::from_rgba(include_bytes!("../icons/tray.rgba").to_vec(), 32, 32)
                .ok()?;
        tray_icon::TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("crabfarm")
            .with_icon(icon)
            .build()
            .ok()
    })();
    (tray, quitting)
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 760.0])
            .with_min_inner_size([640.0, 520.0])
            .with_icon(egui::IconData {
                rgba: include_bytes!("../icons/tray.rgba").to_vec(),
                width: 32,
                height: 32,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "crabfarm",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
