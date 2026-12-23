//! iced controller. Backend work remains in the bounded, injected worker.
mod activity_highlights;
mod dialogs;
mod keyboard_button;
#[cfg(test)]
mod layout_tests;
mod settings;
mod software_updates;
mod style;
#[cfg(windows)]
mod system_theme;
#[cfg(test)]
mod tests;
mod view;
mod wake;

use crate::{
    activity::{DestinationFilter, JobFilters, StatusFilter},
    backend::{self, Request},
    model::{AccentChoice, Tab, ThemeChoice},
    state::{Confirmation, Dialog, State},
    worker::Worker,
};
use iced::widget::text_editor;
use iced::{Subscription, Task, Theme, window};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RepositoryFilter {
    #[default]
    All,
    Enabled,
    Disabled,
    Unavailable,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    CheckUpdate,
    OpenReleases,
    InstallUpdate,
    AutoInstallUpdate(bool),
    Tab(Tab),
    SettingsSection(SettingsSection),
    PeerDetails(crabfarm::proto::NodeId),
    FarmMap,
    MachineTest(crabfarm::proto::NodeId, bool),
    TestRemoteBuild(crabfarm::proto::NodeId),
    ActivityPage(usize),
    ActivityPageSize(usize),
    Destination(DestinationFilter),
    Status(StatusFilter),
    ClearFilters,
    Setup,
    JoinFarm,
    Invite,
    Start,
    NodeControl,
    Stop,
    Restart,
    Confirm(Confirmation),
    RouteEnable(bool),
    SelectCoordinator(crabfarm::proto::NodeId),
    CheckCoordinator,
    RouteRemote,
    EnableRepositoryRouting,
    CheckMachine,
    MaintainMachine,
    Maintenance,
    RepositoryFilter(RepositoryFilter),
    ToggleRepository(usize),
    DiagnosticDetails,
    Browse,
    Repository(usize, RepositoryAction),
    OpenCache,
    ChangeCache,
    BrowseCache,
    EditCache,
    CacheMode(crabfarm::cache_admin::ChangeMode),
    Diagnostics,
    Theme(ThemeChoice),
    Accent(AccentChoice),
    #[cfg(windows)]
    MinimizeToTray(bool),
    BuildMode(crabfarm::config::BuildMode),
    ProcMacroPolicy(crabfarm::config::ProcMacroPolicy),
    AcceptRemote(bool),
    ApplyCapacity,
    CacheEnabled(bool),
    RetainBlobs(bool),
    CacheWorktrees(bool),
    ApplyCacheSettings,
    HostRemoteBuild(bool),
    ApplyRemoteBuildSettings,
    CloseDialog,
    Submit,
    GenerateInvite,
    UseInviteAddress(usize),
    RevealInvite,
    CopyInvite,
    BackToTop,
}

#[derive(Clone, Copy)]
pub(super) enum RepositoryAction {
    RemoteBuild,
    RouteEnable(bool),
    Diagnostics,
    Maintenance,
}

#[derive(Clone, Copy)]
pub(super) enum Input {
    CacheResultsLimit,
    CacheInputsLimit,
    CacheMaxAge,
    ServingSlots,
    LocalSlots,
    Project,
    CachePath,
    Search,
    Name,
    Code,
    Address,
}

impl Input {
    fn placeholder(self, label: &'static str) -> &'static str {
        match self {
            Self::Address => "192.168.1.25:47070 or buildbox.tailnet:47070",
            Self::Project => "Absolute path to a repository or worktree",
            Self::CachePath => "Absolute path to an empty cache folder",
            _ => label,
        }
    }
}

// Do not derive Debug: input messages may contain a join code.
#[derive(Clone)]
pub(crate) enum Message {
    UpdateTick,
    Tick,
    #[cfg(not(windows))]
    SystemTheme(iced::theme::Mode),
    Opened(window::Id),
    #[cfg(target_os = "linux")]
    TrayReady(Option<crate::tray::Tray>),
    Window(window::Id, window::Event),
    Act(Action),
    PageScrolled(iced::widget::scrollable::Viewport),
    Input(Input, Zeroizing<String>),
    Folder(Option<String>),
    CacheFolder(Option<String>),
    Text(usize, text_editor::Action),
    Cell(usize, usize, text_editor::Action),
    Keyboard(iced::keyboard::Event),
    #[cfg(windows)]
    Noop,
    #[cfg(windows)]
    SystemThemeChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MachineRole {
    Owner,
    Member,
    Unknown,
    NoFarm,
}

impl MachineRole {
    fn label(self) -> &'static str {
        match self {
            Self::Owner => "Farm owner · node",
            Self::Member => "Farm member · node",
            Self::Unknown => "Farm member · role unavailable",
            Self::NoFarm => "No farm",
        }
    }
}

pub(super) enum Badge {
    Local(&'static str),
    Farm(MachineRole),
    Status(&'static str, view::machines::Tone),
}

impl Badge {
    fn label(&self) -> &'static str {
        match self {
            Self::Local(label) | Self::Status(label, _) => label,
            Self::Farm(role) => role.label(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CoordinatorPeer {
    pub(super) id: crabfarm::proto::NodeId,
    pub(super) label: String,
}

pub(super) enum Block {
    RepositoryRow {
        index: usize,
        expanded: bool,
    },
    Text {
        content: text_editor::Content,
        size: f32,
        height: f32,
        success: bool,
    },
    Checkbox {
        label: &'static str,
        checked: bool,
        action: Action,
        enabled: bool,
    },
    CheckboxWithTooltip {
        label: &'static str,
        checked: bool,
        action: Action,
        enabled: bool,
        tooltip: &'static str,
    },
    Badges(Vec<Badge>),
    FarmMap(Vec<view::farm_map::FarmMachine>),
    MachineMetrics(Vec<view::machines::Metric>),
    MachineTest(view::machines::CompileTest),
    Buttons(Vec<(&'static str, Action, bool)>),
    ButtonsWithTooltip(Vec<(&'static str, Action, bool)>, &'static str),
    NoteWithTooltip(String, &'static str),
    InviteAddresses(Vec<String>),
    SettingsNavigation,
    ActivityFilters,
    ActivityPagination(text_editor::Content),
    ActivitySpacer {
        height: f32,
    },
    LocalDecisions(Vec<crabfarm::local_guidance::LocalDecision>),
    Input(Input, &'static str),
    CoordinatorPicker(Vec<CoordinatorPeer>),
    CapacityInputs,
    Chart,
    CompileChart(view::compile_chart::CompileChart),
    Secret,
    JobRow {
        id: Option<crabfarm::proto::JobId>,
        cells: [text_editor::Content; 7],
        started_at: Option<String>,
    },
}

pub(crate) struct Dashboard {
    updates: software_updates::Updates,
    state: State,
    settings_section: SettingsSection,
    window: window::Id,
    active: bool,
    hidden: bool,
    system_dark: bool,
    cache_settings: settings::CacheDraft,
    remote_build_settings: Option<bool>,
    serving_slots: Option<String>,
    local_slots: Option<String>,
    accepting: Option<bool>,
    project: String,
    cache_destination: String,
    cache_mode: crabfarm::cache_admin::ChangeMode,
    expanded_repository: Option<std::path::PathBuf>,
    repository_filter: RepositoryFilter,
    diagnostic_details: bool,
    checked_row: Option<std::path::PathBuf>,
    search: String,
    name: String,
    address: String,
    code: Zeroizing<String>,
    code_generation: usize,
    activity_page: usize,
    activity_page_size: usize,
    activity_scroll_y: f32,
    activity_highlights: activity_highlights::Highlights,
    activity_cells: view::ActivityCells,
    filters: JobFilters,
    expanded: std::collections::HashSet<crabfarm::proto::NodeId>,
    farm_map: bool,
    blocks: Vec<Block>,
    dialog_blocks: Vec<Block>,
    status: text_editor::Content,
    wake: wake::Gate,
    tray: Option<crate::tray::Tray>,
    #[cfg(windows)]
    startup_window_pending: bool,
    show_back_to_top: bool,
}

// Rebuild the virtual Activity window once scrolling has moved a few rows.
const ACTIVITY_SCROLL_REBUILD: f32 = 240.;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SettingsSection {
    #[default]
    Appearance,
    Builds,
    MachineSetup,
    Cache,
    Startup,
    Updates,
}

impl SettingsSection {
    const ALL: [Self; 6] = [
        Self::Appearance,
        Self::Builds,
        Self::MachineSetup,
        Self::Cache,
        Self::Startup,
        Self::Updates,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Builds => "Builds",
            Self::MachineSetup => "Machine setup",
            Self::Cache => "Cache",
            Self::Startup => "Startup",
            Self::Updates => "Updates",
        }
    }
}

impl Dashboard {
    fn with_state(state: State, window: window::Id) -> Self {
        let wake = wake::Gate {
            deadline: std::sync::Arc::new(std::sync::Mutex::new(None)),
            worker: state.wake_signal(),
            tray: Default::default(),
            instance: None,
        };
        let mut this = Self {
            updates: Default::default(),
            state,
            settings_section: SettingsSection::default(),
            window,
            active: true,
            hidden: false,
            #[cfg(windows)]
            system_dark: system_theme::is_dark(),
            #[cfg(not(windows))]
            system_dark: false,
            cache_settings: Default::default(),
            remote_build_settings: Default::default(),
            serving_slots: None,
            local_slots: None,
            accepting: None,
            project: String::new(),
            cache_destination: String::new(),
            cache_mode: crabfarm::cache_admin::ChangeMode::Migrate,
            expanded_repository: None,
            repository_filter: RepositoryFilter::All,
            diagnostic_details: false,
            checked_row: None,
            search: String::new(),
            name: String::new(),
            address: String::new(),
            code: Zeroizing::new(String::new()),
            code_generation: 0,
            activity_page: 0,
            activity_page_size: 20,
            activity_scroll_y: 0.,
            activity_highlights: Default::default(),
            activity_cells: Default::default(),
            filters: JobFilters::default(),
            expanded: Default::default(),
            farm_map: true,
            blocks: vec![],
            dialog_blocks: vec![],
            status: text_editor::Content::new(),
            wake,
            tray: None,
            #[cfg(windows)]
            startup_window_pending: false,
            show_back_to_top: false,
        };
        this.rebuild();
        this
    }

    fn capacity_values(&self) -> Option<(u32, u32, bool)> {
        let settings = &self.state.snapshot.as_ref()?.settings;
        let slots = self
            .serving_slots
            .as_ref()
            .map_or(Some(settings.slots), |v| v.trim().parse().ok())?;
        let local = self
            .local_slots
            .as_ref()
            .map_or(Some(settings.local_slots), |v| v.trim().parse().ok())?;
        (slots <= crabfarm::proto::MAX_JOBS && (1..=crabfarm::proto::MAX_JOBS).contains(&local))
            .then_some((
                slots,
                local,
                self.accepting.unwrap_or(settings.accept_remote_jobs),
            ))
    }

    fn capacity_changes(&self) -> Option<(u32, u32, bool)> {
        let saved = &self.state.snapshot.as_ref()?.settings;
        self.capacity_values()
            .filter(|values| *values != (saved.slots, saved.local_slots, saved.accept_remote_jobs))
    }

    fn selected_repository(&self) -> Option<std::path::PathBuf> {
        let path = self.project.trim();
        (!path.is_empty()).then(|| path.into())
    }

    pub(crate) fn settings() -> iced::Settings {
        style::settings()
    }

    fn window_settings() -> window::Settings {
        window::Settings {
            size: iced::Size::new(1080., 760.),
            min_size: Some(iced::Size::new(640., 520.)),
            position: window::Position::Centered,
            exit_on_close_request: false,
            icon: window::icon::from_rgba(include_bytes!("../../icons/tray.rgba").to_vec(), 32, 32)
                .ok(),
            ..Default::default()
        }
    }

    pub(crate) fn boot(
        instance: std::sync::Arc<crabfarm::ui::Instance>,
        // Only the Windows window/tray integration starts hidden; the parameter
        // stays in the signature on every platform so main.rs is unchanged.
        #[cfg_attr(not(windows), allow(unused_variables))] start_in_tray: bool,
    ) -> (Self, Task<Message>) {
        let (id, open) = window::open(Self::window_settings());
        let open = open.map(Message::Opened);
        #[cfg(not(windows))]
        let open = Task::batch([open, iced::system::theme().map(Message::SystemTheme)]);
        let mut dashboard = Self::with_state(State::new(Worker::spawn(backend::handler())), id);
        #[cfg(windows)]
        if start_in_tray {
            dashboard.startup_window_pending = true;
            dashboard.hidden = true;
            dashboard.active = false;
        }
        dashboard.wake.instance = Some(instance);
        (dashboard, open)
    }

    pub(crate) fn title(&self, _: window::Id) -> String {
        std::env::var("CRABFARM_UI_INSTANCE")
            .map(|s| format!("crabfarm — {s}"))
            .unwrap_or_else(|_| "crabfarm".into())
    }
    pub(crate) fn theme(&self, _: window::Id) -> Option<Theme> {
        Some(style::theme(
            self.state.accent,
            self.state.theme.is_dark(self.system_dark),
        ))
    }
    pub(crate) fn subscription(&self) -> Subscription<Message> {
        if let Ok(mut deadline) = self.wake.deadline.lock() {
            *deadline = self.state.next_wake(
                self.active,
                self.state.tab == Tab::Settings
                    && self.settings_section == SettingsSection::Cache
                    && self.state.dialog.is_none(),
            );
        }
        Subscription::batch([
            if self.updates.enabled()
                || self.updates.busy()
                || (self.updates.last_checked().is_some()
                    && self.state.tab == Tab::Settings
                    && self.settings_section == SettingsSection::Updates)
            {
                iced::time::every(std::time::Duration::from_millis(if self.updates.busy() {
                    250
                } else {
                    1000
                }))
                .map(|_| Message::UpdateTick)
            } else {
                Subscription::none()
            },
            #[cfg(not(windows))]
            iced::system::theme_changes().map(Message::SystemTheme),
            iced::time::every(std::time::Duration::from_millis(100))
                .with(self.wake.clone())
                .filter_map(|(gate, now)| gate.due(now).then_some(Message::Tick)),
            window::events().filter_map(|(id, event)| {
                matches!(
                    event,
                    window::Event::Focused
                        | window::Event::Unfocused
                        | window::Event::CloseRequested
                )
                .then_some(Message::Window(id, event))
            }),
            iced::event::listen_with(|event, _, _| keyboard_shortcut(event)),
            #[cfg(windows)]
            iced::system::theme_changes().map(|_| Message::SystemThemeChanged),
        ])
    }

    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        let task = match message {
            Message::UpdateTick => {
                let changed = self.updates.tick();
                if self.updates.should_auto_restart() {
                    return self.restart_updated_ui();
                }
                if self.state.auto_install_updates_ready()
                    && self.updates.can_install()
                    && self.updates.auto_retry_ready()
                    && !self.state.busy
                    && self.state.dialog.is_none()
                    && self.state.snapshot.as_ref().is_some_and(|s| {
                        !s.running
                            || (s.local.is_some()
                                && s.counter("update.idle_seconds")
                                    >= crabfarm::proto::AUTO_UPDATE_IDLE_SECS)
                    })
                {
                    self.updates.install_automatic();
                    self.rebuild();
                } else if changed
                    || (self.state.tab == Tab::Settings
                        && self.settings_section == SettingsSection::Updates)
                {
                    self.rebuild();
                }
                return Task::none();
            }
            #[cfg(not(windows))]
            Message::SystemTheme(mode) => {
                self.system_dark = mode == iced::theme::Mode::Dark;
                return Task::none();
            }
            #[cfg(windows)]
            Message::SystemThemeChanged => {
                self.system_dark = system_theme::is_dark();
                return Task::none();
            }
            Message::Opened(id) => {
                crate::diagnostics::event("window_opened");
                self.window = id;
                #[cfg(any(windows, target_os = "macos"))]
                {
                    let available = self.init_native_tray();
                    #[cfg(windows)]
                    if available {
                        if self.startup_window_pending {
                            self.hidden = true;
                            self.active = false;
                            self.startup_window_pending = false;
                            return window::set_mode(self.window, window::Mode::Hidden);
                        }
                        return self.sync_minimize_to_tray();
                    }
                    #[cfg(target_os = "macos")]
                    let _ = available;
                }
                #[cfg(target_os = "linux")]
                {
                    if self.tray.is_some() {
                        return Task::none();
                    }
                    let running = self.state.snapshot.as_ref().is_some_and(|s| s.running);
                    Task::perform(
                        crate::tray::Tray::new(self.wake.tray.clone(), running),
                        Message::TrayReady,
                    )
                }
                #[cfg(not(target_os = "linux"))]
                Task::none()
            }
            #[cfg(target_os = "linux")]
            Message::TrayReady(tray) => {
                if tray.is_none() {
                    // Failed startup may publish a final service notification.
                    // A successful adapter must retain any queued wake signal.
                    self.wake
                        .tray
                        .store(false, std::sync::atomic::Ordering::Release);
                }
                self.tray = tray;
                crate::diagnostics::event(if self.tray.is_some() {
                    "tray_ready"
                } else {
                    "tray_unavailable"
                });
                self.sync_tray_status()
            }
            Message::Window(id, event) if id == self.window => {
                match event {
                    window::Event::Focused => {
                        self.active = true;
                        #[cfg(windows)]
                        {
                            self.system_dark = system_theme::is_dark();
                        }
                    }
                    window::Event::Unfocused => self.active = false,
                    window::Event::CloseRequested => {
                        if self.updates.installing() {
                            return Task::none();
                        }
                        if crate::model::hide_to_tray(
                            self.tray.as_ref().is_some_and(|tray| tray.available()),
                            false,
                        ) {
                            crate::diagnostics::event("hide_to_tray");
                            self.active = false;
                            self.hidden = true;
                            // Wayland cannot hide a winit window. Keep the daemon and
                            // dashboard alive and recreate only its presentation window.
                            #[cfg(target_os = "linux")]
                            return window::close(id);
                            #[cfg(not(target_os = "linux"))]
                            return window::set_mode(id, window::Mode::Hidden);
                        }
                        crate::diagnostics::event("close_without_tray");
                        return iced::exit();
                    }
                    _ => {}
                }
                Task::none()
            }
            Message::Tick => {
                let mut tasks = Vec::new();
                // Never interrupt an update that is itself installing: the
                // setup's request stays pending until the install finishes.
                if !self.updates.installing()
                    && self
                        .wake
                        .instance
                        .as_ref()
                        .is_some_and(|i| i.take_quit_request())
                {
                    // The installer, an update or an uninstall wants this
                    // instance gone so it can replace or remove the files.
                    crate::diagnostics::event("quit_requested");
                    self.tray = None;
                    return iced::exit();
                }
                if self
                    .wake
                    .instance
                    .as_ref()
                    .is_some_and(|i| i.take_open_request())
                {
                    self.state.ui_opened();
                    tasks.push(self.restore());
                }
                while let Some(action) = self.tray.as_ref().and_then(|t| t.take_action()) {
                    match action {
                        crate::tray::TrayAction::Quit => {
                            if self.updates.installing() {
                                continue;
                            }
                            crate::diagnostics::event("tray_quit");
                            self.tray = None;
                            return iced::exit();
                        }
                        crate::tray::TrayAction::Refresh => self.state.send(Request::Snapshot),
                        crate::tray::TrayAction::Page(tab) => {
                            self.state.ui_opened();
                            let changed_page = self.state.tab != tab;
                            self.tray_page(tab);
                            if changed_page && self.state.dialog.is_none() {
                                tasks.push(Self::scroll_page_to_top());
                            }
                            tasks.push(self.restore());
                        }
                        crate::tray::TrayAction::Open => {
                            self.state.ui_opened();
                            tasks.push(self.restore());
                        }
                        #[cfg(any(target_os = "linux", test))]
                        crate::tray::TrayAction::Availability(false) if self.hidden => {
                            tasks.push(self.restore())
                        }
                        #[cfg(any(target_os = "linux", test))]
                        crate::tray::TrayAction::Availability(_) => {}
                    }
                }
                #[cfg(windows)]
                let previous_minimize_to_tray = self.state.minimize_to_tray;
                let changed = self.state.tick(
                    self.active && !self.hidden,
                    self.state.tab == Tab::Settings
                        && self.settings_section == SettingsSection::Cache
                        && self.state.dialog.is_none(),
                );
                #[cfg(windows)]
                if previous_minimize_to_tray != self.state.minimize_to_tray {
                    tasks.push(self.sync_minimize_to_tray());
                }
                if changed || !tasks.is_empty() {
                    if !self.state.busy
                        && let Some(snapshot) = &self.state.snapshot
                        && self.capacity_values()
                            == Some((
                                snapshot.settings.slots,
                                snapshot.settings.local_slots,
                                snapshot.settings.accept_remote_jobs,
                            ))
                    {
                        self.serving_slots = None;
                        self.local_slots = None;
                        self.accepting = None;
                    }
                    if !self.state.busy
                        && let Some(snapshot) = &self.state.snapshot
                        && self.cache_settings_values()
                            == Some(crabfarm::settings::CacheSettings::from(&snapshot.settings))
                    {
                        self.cache_settings = Default::default();
                    }
                    if !self.state.busy
                        && let Some(snapshot) = &self.state.snapshot
                        && self
                            .remote_build_settings_changes(&snapshot.settings)
                            .is_none()
                    {
                        self.remote_build_settings = Default::default();
                    }
                    if self.name.is_empty()
                        && self.state.dialog.is_none()
                        && let Some(s) = &self.state.snapshot
                    {
                        self.name = s.settings.node_name.clone();
                    }
                    self.rebuild();
                }
                tasks.push(self.sync_tray_status());
                return Task::batch(tasks);
            }
            Message::Act(action) => {
                let previous = (self.state.tab, self.settings_section);
                let task = self.act(action);
                if previous != (self.state.tab, self.settings_section) {
                    Task::batch([task, Self::scroll_page_to_top()])
                } else {
                    task
                }
            }
            Message::PageScrolled(viewport) => {
                self.show_back_to_top = viewport.absolute_offset().y > 240.;
                if self.state.tab == Tab::Activity && self.activity_page_size > 100 {
                    let offset = viewport.absolute_offset().y;
                    if (self.activity_scroll_y - offset).abs() > ACTIVITY_SCROLL_REBUILD {
                        self.activity_scroll_y = offset;
                        self.rebuild_page();
                    }
                }
                return Task::none();
            }
            Message::Input(input, value) => {
                let mut changed = false;
                if !self.state.busy || matches!(input, Input::Search) {
                    match input {
                        Input::Code
                            if matches!(
                                self.state.dialog,
                                Some(Dialog::Setup | Dialog::JoinFarm)
                            ) =>
                        {
                            self.code.zeroize();
                            self.code = value;
                            changed = true;
                        }
                        Input::Name if self.state.dialog.is_some() => {
                            self.name = value.to_string();
                            changed = true;
                        }
                        Input::Address if matches!(self.state.dialog, Some(Dialog::Invite)) => {
                            self.address = value.to_string();
                            changed = true;
                        }
                        Input::CachePath
                            if matches!(self.state.dialog, Some(Dialog::ChangeCache)) =>
                        {
                            self.cache_destination = value.to_string();
                            changed = true;
                        }
                        Input::CacheResultsLimit | Input::CacheInputsLimit | Input::CacheMaxAge
                            if self.state.dialog.is_none() =>
                        {
                            if matches!(input, Input::CacheResultsLimit) {
                                self.cache_settings.results = Some(value.to_string());
                            } else if matches!(input, Input::CacheInputsLimit) {
                                self.cache_settings.inputs = Some(value.to_string());
                            } else {
                                self.cache_settings.age = Some(value.to_string());
                            }
                            changed = true;
                        }
                        Input::ServingSlots | Input::LocalSlots if self.state.dialog.is_none() => {
                            if matches!(input, Input::ServingSlots) {
                                self.serving_slots = Some(value.to_string());
                            } else {
                                self.local_slots = Some(value.to_string());
                            }
                            changed = true;
                        }
                        Input::Project if self.state.dialog.is_none() => {
                            if self.project != value.as_str() {
                                self.project = value.to_string();
                                self.state.select_repository(self.selected_repository());
                                changed = true;
                            }
                        }
                        Input::Search if self.state.dialog.is_none() => {
                            self.search = value.to_string();
                            self.activity_page = 0;
                            self.activity_scroll_y = 0.;
                            changed = true;
                        }
                        _ => {}
                    }
                }
                // Text input changes are frequent. Rebuild only the subtree whose
                // displayed value depends on this field, not both page and dialog.
                if changed {
                    if matches!(
                        input,
                        Input::Name | Input::Code | Input::Address | Input::CachePath
                    ) {
                        self.rebuild_dialog();
                    } else {
                        self.rebuild_page();
                    }
                }
                return Task::none();
            }
            Message::CacheFolder(path) => {
                if !self.state.busy
                    && matches!(self.state.dialog, Some(Dialog::ChangeCache))
                    && let Some(path) = path
                {
                    self.cache_destination = path;
                }
                Task::none()
            }
            Message::Folder(path) => {
                if self.state.dialog.is_none()
                    && !self.state.busy
                    && let Some(path) = path
                {
                    self.project = view::display_path(std::path::Path::new(&path));
                    self.state.select_repository(self.selected_repository());
                }
                Task::none()
            }
            Message::Text(index, action) => {
                if index == usize::MAX {
                    if self.state.dialog.is_none() && !action.is_edit() {
                        self.status.perform(action);
                    }
                    return Task::none();
                }
                let blocks = if self.state.dialog.is_some() {
                    &mut self.dialog_blocks
                } else {
                    &mut self.blocks
                };
                if let Some(Block::Text { content, .. } | Block::ActivityPagination(content)) =
                    blocks.get_mut(index)
                    && !action.is_edit()
                {
                    content.perform(action);
                }
                return Task::none();
            }
            Message::Cell(index, cell, action) => {
                if self.state.dialog.is_none()
                    && !action.is_edit()
                    && let Some(Block::JobRow { cells, .. }) = self.blocks.get_mut(index)
                    && let Some(content) = cells.get_mut(cell)
                {
                    content.perform(action);
                }
                return Task::none();
            }
            Message::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                use iced::keyboard::key::Named;
                match key {
                    iced::keyboard::Key::Named(Named::Tab) => {
                        return if modifiers.shift() {
                            iced::widget::operation::focus_previous()
                        } else {
                            iced::widget::operation::focus_next()
                        };
                    }
                    iced::keyboard::Key::Named(Named::Escape) if self.state.dialog.is_some() => {
                        self.close_dialog();
                        Task::none()
                    }
                    _ => return Task::none(),
                }
            }
            _ => return Task::none(),
        };
        self.rebuild();
        task
    }

    fn sync_tray_status(&mut self) -> Task<Message> {
        let running = self.state.snapshot.as_ref().is_some_and(|s| s.running);
        let Some(tray) = self.tray.as_mut() else {
            return Task::none();
        };
        #[cfg(any(windows, target_os = "macos"))]
        {
            tray.set_running(running);
            Task::none()
        }
        #[cfg(target_os = "linux")]
        tray.set_running(running).discard()
    }

    fn scroll_page_to_top() -> Task<Message> {
        iced::widget::operation::scroll_to(
            "dashboard-page-scroll",
            iced::widget::operation::AbsoluteOffset {
                x: None,
                y: Some(0.),
            },
        )
    }

    fn tray_page(&mut self, tab: Tab) {
        // A tray shortcut changes only the underlying page, never dialog state.
        if self.state.tab != tab {
            self.show_back_to_top = false;
        }
        self.state.tab = tab;
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn init_native_tray(&mut self) -> bool {
        if self.tray.is_none() {
            let running = self.state.snapshot.as_ref().is_some_and(|s| s.running);
            self.tray = crate::tray::Tray::new(self.wake.tray.clone(), running);
            crate::diagnostics::event(if self.tray.is_some() {
                "tray_ready"
            } else {
                "tray_unavailable"
            });
        }
        self.tray.is_some()
    }

    #[cfg(windows)]
    fn sync_minimize_to_tray(&self) -> Task<Message> {
        if self.tray.is_none() {
            return Task::none();
        }
        let enabled = self.state.minimize_to_tray;
        window::run(self.window, move |window| {
            crate::minimize_to_tray::install(window, enabled);
        })
        .map(|_| Message::Noop)
    }

    fn restore(&mut self) -> Task<Message> {
        crate::diagnostics::event("restore_from_tray");
        self.active = true;
        #[cfg(windows)]
        let open_window = std::mem::take(&mut self.startup_window_pending);
        #[cfg(not(windows))]
        let open_window = cfg!(target_os = "linux") && self.hidden;
        if open_window {
            self.hidden = false;
            let (id, open) = window::open(Self::window_settings());
            self.window = id;
            return open.map(Message::Opened);
        }
        self.hidden = false;
        Task::batch([
            window::set_mode(self.window, window::Mode::Windowed),
            window::minimize(self.window, false),
            window::gain_focus(self.window),
        ])
    }

    fn restart_updated_ui(&mut self) -> Task<Message> {
        crate::diagnostics::event("ui_restart_requested cause=update");
        crate::RESTART_UPDATED_UI.store(true, std::sync::atomic::Ordering::Relaxed);
        self.tray = None;
        iced::exit()
    }

    fn act(&mut self, action: Action) -> Task<Message> {
        if (self.updates.installing() || self.updates.restart())
            && !matches!(
                action,
                Action::Tab(_) | Action::SettingsSection(_) | Action::BackToTop
            )
        {
            return Task::none();
        }
        let dialog_action = matches!(
            action,
            Action::CloseDialog
                | Action::Submit
                | Action::Stop
                | Action::Restart
                | Action::GenerateInvite
                | Action::UseInviteAddress(_)
                | Action::RevealInvite
                | Action::CopyInvite
                | Action::BrowseCache
                | Action::EditCache
                | Action::CacheMode(_)
        );
        if self.state.dialog.is_some() && !dialog_action {
            return Task::none();
        }
        #[cfg(windows)]
        let local_preference = matches!(action, Action::MinimizeToTray(_));
        #[cfg(not(windows))]
        let local_preference = false;
        if self.state.busy
            && !local_preference
            && !matches!(
                action,
                Action::Tab(_)
                    | Action::SettingsSection(_)
                    | Action::CloseDialog
                    | Action::RevealInvite
                    | Action::CopyInvite
                    | Action::Theme(_)
                    | Action::Accent(_)
                    | Action::AutoInstallUpdate(_)
                    | Action::ToggleRepository(_)
                    | Action::RepositoryFilter(_)
                    | Action::DiagnosticDetails
                    | Action::PeerDetails(_)
                    | Action::FarmMap
                    | Action::ActivityPage(_)
                    | Action::ActivityPageSize(_)
                    | Action::Destination(_)
                    | Action::Status(_)
                    | Action::ClearFilters
                    | Action::BackToTop
                    | Action::OpenReleases
            )
        {
            return Task::none();
        }
        match action {
            Action::CheckUpdate => self.updates.check(),
            Action::OpenReleases => {
                if software_updates::open_releases().is_err() {
                    self.state.set_error_message(
                        format!(
                            "Could not open the browser. Visit {}",
                            software_updates::RELEASES_URL
                        ),
                        std::time::Instant::now(),
                    );
                }
            }
            Action::AutoInstallUpdate(enabled) if self.updates.enabled() => {
                self.state.set_auto_install_updates(enabled);
            }
            Action::AutoInstallUpdate(_) => {}
            Action::InstallUpdate => {
                if !self.updates.can_install() {
                    return Task::none();
                }
                if self.state.snapshot.as_ref().is_some_and(|s| s.running) {
                    return self.open_dialog(Dialog::Confirm(Confirmation::InstallUpdate));
                }
                if self.state.snapshot.as_ref().is_some_and(|s| !s.running) {
                    self.updates.install(false);
                }
            }
            Action::Tab(tab) => {
                if self.state.tab != tab {
                    self.show_back_to_top = false;
                    self.activity_scroll_y = 0.;
                }
                self.state.tab = tab;
            }
            Action::SettingsSection(section) => {
                if self.state.tab != Tab::Settings || self.settings_section != section {
                    self.show_back_to_top = false;
                }
                self.state.tab = Tab::Settings;
                self.settings_section = section;
            }
            Action::FarmMap => self.farm_map = !self.farm_map,
            Action::PeerDetails(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
            }
            Action::TestRemoteBuild(peer) => {
                if self.remote_build_blocker(peer).is_none()
                    && self.state.try_send(Request::TestRemoteBuild(peer))
                {
                    self.state.testing_remote_build = Some(peer);
                    self.state.remote_build_tests.remove(&peer);
                    self.state.set_progress_message("Testing Remote Build…");
                }
            }
            Action::MachineTest(peer, reverse) => {
                if self.state.snapshot.as_ref().is_some_and(|s| {
                    s.supports_machine_tests()
                        && s.peers
                            .iter()
                            .any(|(info, status)| info.node_id == peer && status.is_some())
                        && (!reverse || s.peer_farm_host(peer).is_some())
                }) && self.state.try_send(Request::MachineTest { peer, reverse })
                {
                    self.state.machine_tests.remove(&(peer, reverse));
                    self.state.testing_machine = Some((peer, reverse));
                    self.state
                        .set_progress_message("Running a remote compile test…");
                }
            }
            Action::ActivityPage(page) => {
                self.activity_page = page;
                self.activity_scroll_y = 0.;
            }
            Action::ActivityPageSize(size) => {
                if [20, 50, 100, 200, 500].contains(&size) {
                    self.activity_page_size = size;
                    self.activity_page = 0;
                    self.activity_scroll_y = 0.;
                }
            }
            Action::Destination(filter) => {
                self.filters.destination = filter;
                self.activity_page = 0;
                self.activity_scroll_y = 0.;
            }
            Action::Status(filter) => {
                self.filters.status = filter;
                self.activity_page = 0;
                self.activity_scroll_y = 0.;
            }
            Action::ClearFilters => {
                self.filters = Default::default();
                self.search.clear();
                self.activity_page = 0;
                self.activity_scroll_y = 0.;
            }
            Action::Theme(theme) => {
                #[cfg(windows)]
                if theme == ThemeChoice::System {
                    self.system_dark = system_theme::is_dark();
                }
                self.state.theme = theme;
                self.state.appearance_changed();
            }
            #[cfg(windows)]
            Action::MinimizeToTray(enabled) => {
                self.state.minimize_to_tray = enabled;
                self.state.appearance_changed();
                return self.sync_minimize_to_tray();
            }
            Action::Accent(accent) => {
                self.state.accent = accent;
                self.state.appearance_changed();
            }
            Action::CacheEnabled(value) => self.cache_settings.enabled = Some(value),
            Action::HostRemoteBuild(value) => self.remote_build_settings = Some(value),
            Action::ApplyRemoteBuildSettings => {
                if let Some(settings) = self.remote_build_settings_to_apply() {
                    self.state.send(Request::RemoteBuildSettings(settings));
                }
            }
            Action::CacheWorktrees(value) => self.cache_settings.worktrees = Some(value),
            Action::RetainBlobs(value) => self.cache_settings.retain = Some(value),
            Action::ApplyCacheSettings => {
                if let Some(settings) = self.cache_settings_changes()
                    && self.state.try_send(Request::CacheSettings(settings))
                {
                    self.cache_settings.enabled = Some(settings.cache);
                    self.cache_settings.retain = Some(settings.retain_blobs);
                    self.cache_settings.worktrees = Some(settings.cache_worktrees);
                    self.cache_settings.results = Some(settings.cache_entries_max_gb.to_string());
                    self.cache_settings.inputs = Some(settings.cache_max_gb.to_string());
                    self.cache_settings.age = Some(settings.cache_max_age_days.to_string());
                }
            }
            Action::AcceptRemote(accepting) => self.accepting = Some(accepting),
            Action::ApplyCapacity => {
                if let Some((slots, local_slots, accepting)) = self.capacity_changes()
                    && self.state.try_send(Request::Capacity {
                        slots,
                        local_slots,
                        accepting,
                    })
                {
                    self.serving_slots = Some(slots.to_string());
                    self.local_slots = Some(local_slots.to_string());
                    self.accepting = Some(accepting);
                }
            }
            Action::BuildMode(mode) => {
                if self
                    .state
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.settings.build_mode() != mode)
                {
                    self.state.send(Request::BuildMode(mode));
                }
            }
            Action::ProcMacroPolicy(policy) => {
                if self
                    .state
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.settings.proc_macro_policy != policy)
                {
                    self.state.send(Request::ProcMacroPolicy(policy));
                }
            }
            Action::Setup => return self.open_dialog(Dialog::Setup),
            Action::JoinFarm => return self.open_dialog(Dialog::JoinFarm),
            Action::Invite => return self.open_dialog(Dialog::Invite),
            Action::NodeControl => return self.open_dialog(Dialog::NodeControl),
            Action::Confirm(c) => return self.open_dialog(Dialog::Confirm(c)),
            Action::RouteEnable(enabled) => return self.open_dialog(Dialog::RouteEnable(enabled)),
            Action::SelectCoordinator(peer) => {
                if !self.state.busy
                    && self.is_coordinator_peer(peer)
                    && self.state.coordinator != Some(peer)
                {
                    self.state.coordinator = Some(peer);
                    self.state.coordinator_check = None;
                    return self.act(Action::CheckCoordinator);
                }
            }
            Action::CheckCoordinator => {
                if let Some((path, peer, _)) = self.coordinator_target()
                    && self
                        .state
                        .try_send(Request::CheckCoordinator { path, peer })
                {
                    self.state.set_progress_message(
                        "Checking coordinator (admission and toolchain; up to 150 seconds)...",
                    );
                }
            }
            Action::RouteRemote => {
                if let Some((path, peer, profile)) = self.coordinator_target()
                    && self
                        .state
                        .routing
                        .as_ref()
                        .is_some_and(|route| route.remote_capable)
                    && self.state.coordinator_check
                        == Some((
                            peer,
                            crabfarm::remote_build::CoordinatorCheck::Ready(profile),
                        ))
                    && self.state.try_send(Request::RouteRemote {
                        path,
                        peer: peer.to_hex(),
                    })
                {
                    self.state
                        .set_progress_message("Saving Remote Build route...");
                }
            }
            Action::EnableRepositoryRouting => {
                if self.selected_repository().is_some()
                    && let Some(path) = self
                        .state
                        .routing
                        .as_ref()
                        .filter(|status| !status.registered)
                        .and_then(|status| status.common_dir.clone())
                    && self.state.try_send(Request::RouteEnable {
                        path,
                        enabled: true,
                    })
                {
                    self.state
                        .set_progress_message("Enabling repository routing...");
                }
            }
            Action::CloseDialog => self.close_dialog(),
            Action::Submit => {
                self.submit_dialog();
            }
            Action::Start => self.state.send(Request::Start),
            Action::CheckMachine => self.state.send(Request::Diagnostics(None)),
            Action::MaintainMachine => self.state.send(Request::Maintenance(None)),
            Action::Maintenance | Action::Diagnostics => {
                if let Some(path) = self.selected_repository() {
                    self.checked_row = None;
                    self.state.send(if matches!(action, Action::Maintenance) {
                        Request::Maintenance(Some(path))
                    } else {
                        Request::Diagnostics(Some(path))
                    });
                }
            }
            Action::Stop | Action::Restart => {
                if matches!(self.state.dialog, Some(Dialog::NodeControl))
                    && self.state.try_send(if matches!(action, Action::Stop) {
                        Request::Stop
                    } else {
                        Request::Restart
                    })
                {
                    self.close_dialog();
                }
            }
            Action::RepositoryFilter(filter) => {
                self.repository_filter = filter;
                self.expanded_repository = None;
            }
            Action::ToggleRepository(index) => {
                if let Some(repo) = self
                    .state
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.repositories.get(index))
                {
                    self.expanded_repository = (self.expanded_repository.as_ref()
                        != Some(&repo.path))
                    .then(|| repo.path.clone());
                }
            }
            Action::DiagnosticDetails => self.diagnostic_details = !self.diagnostic_details,
            Action::Browse => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Select repository or worktree folder")
                            .pick_folder()
                            .await
                            .map(|f| f.path().display().to_string())
                    },
                    Message::Folder,
                );
            }
            Action::Repository(index, operation) => {
                if let Some(repository) = self
                    .state
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.repositories.get(index))
                    .filter(|repository| repository.available)
                {
                    let path = repository.path.clone();
                    self.project = view::display_path(&repository.path);
                    self.state.select_repository(Some(path.clone()));
                    self.checked_row = Some(path.clone());
                    match operation {
                        RepositoryAction::RemoteBuild => {
                            self.checked_row = None;
                            self.expanded_repository = None;
                            return Self::scroll_page_to_top();
                        }
                        RepositoryAction::RouteEnable(enabled) => {
                            return self.act(Action::RouteEnable(enabled));
                        }
                        RepositoryAction::Diagnostics => {
                            self.state.send(Request::Diagnostics(Some(path)))
                        }
                        RepositoryAction::Maintenance => {
                            self.state.send(Request::Maintenance(Some(path)))
                        }
                    }
                }
            }
            Action::OpenCache => self.state.send(Request::OpenCache),
            Action::ChangeCache => return self.open_dialog(Dialog::ChangeCache),
            Action::EditCache => {
                if matches!(self.state.dialog, Some(Dialog::ChangeCacheConfirm)) {
                    self.state.dialog = Some(Dialog::ChangeCache);
                }
            }
            Action::CacheMode(mode) => {
                if matches!(self.state.dialog, Some(Dialog::ChangeCache)) {
                    self.cache_mode = mode;
                }
            }
            Action::BrowseCache => {
                if matches!(self.state.dialog, Some(Dialog::ChangeCache)) {
                    return Task::perform(
                        async {
                            rfd::AsyncFileDialog::new()
                                .set_title("Select an empty cache folder")
                                .pick_folder()
                                .await
                                .map(|folder| folder.path().display().to_string())
                        },
                        Message::CacheFolder,
                    );
                }
            }
            Action::UseInviteAddress(index) => {
                if matches!(self.state.dialog, Some(Dialog::Invite))
                    && let Some(address) = self
                        .state
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.invite_addresses.get(index))
                {
                    self.address = address.clone();
                }
            }
            Action::GenerateInvite => {
                if matches!(self.state.dialog, Some(Dialog::Invite))
                    && !self.address.trim().is_empty()
                    && self
                        .state
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.in_farm && s.can_invite)
                {
                    self.state
                        .send(Request::Invite(self.address.trim().to_string()));
                }
            }
            Action::RevealInvite => self.state.reveal = !self.state.reveal,
            Action::BackToTop => {
                self.show_back_to_top = false;
                self.activity_scroll_y = 0.;
                return Self::scroll_page_to_top();
            }
            Action::CopyInvite => {
                if !self.state.invite.is_empty()
                    && matches!(self.state.dialog, Some(Dialog::Invite))
                {
                    return iced::clipboard::write(self.state.invite.to_string());
                }
            }
        }
        Task::none()
    }
}

fn keyboard_shortcut(event: iced::Event) -> Option<Message> {
    use iced::keyboard::{Event, Key, key::Named};
    match event {
        iced::Event::Keyboard(
            event @ Event::KeyPressed {
                key: Key::Named(Named::Tab | Named::Escape),
                ..
            },
        ) => Some(Message::Keyboard(event)),
        _ => None,
    }
}
