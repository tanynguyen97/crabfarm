//! iced controller. Backend work remains in the bounded, injected worker.
mod dialogs;
mod keyboard_button;
#[cfg(test)]
mod layout_tests;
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

#[derive(Clone, Copy)]
pub(super) enum Action {
    Tab(Tab),
    PeerDetails(crabfarm::proto::NodeId),
    ActivityPage(usize),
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
    Maintenance,
    DiagnosticDetails,
    AdvancedSetup,
    Browse,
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
    CloseDialog,
    Submit,
    GenerateInvite,
    RevealInvite,
    CopyInvite,
}

#[derive(Clone, Copy)]
pub(super) enum Input {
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
            Self::Address => "desktop.tailnet:47070",
            Self::Project => "Absolute path to a repository or worktree",
            Self::CachePath => "Absolute path to an empty cache folder",
            _ => label,
        }
    }
}

// Do not derive Debug: input messages may contain a join code.
#[derive(Clone)]
pub(crate) enum Message {
    Tick,
    #[cfg(not(windows))]
    SystemTheme(iced::theme::Mode),
    Opened(window::Id),
    Window(window::Id, window::Event),
    Act(Action),
    Input(Input, Zeroizing<String>),
    Folder(Option<String>),
    CacheFolder(Option<String>),
    Text(usize, text_editor::Action),
    Cell(usize, usize, text_editor::Action),
    Keyboard(iced::keyboard::Event),
    Noop,
    #[cfg(windows)]
    SystemThemeChanged,
}

pub(super) enum Block {
    Text {
        content: text_editor::Content,
        size: f32,
        height: f32,
    },
    #[cfg(windows)]
    MinimizeToTray(bool),
    Buttons(Vec<(&'static str, Action, bool)>),
    Input(Input, &'static str),
    Chart,
    Secret,
    JobRow([text_editor::Content; 6]),
}

pub(crate) struct Dashboard {
    state: State,
    window: window::Id,
    active: bool,
    system_dark: bool,
    project: String,
    cache_destination: String,
    cache_mode: crabfarm::cache_admin::ChangeMode,
    diagnostic_details: bool,
    advanced_setup: bool,
    search: String,
    name: String,
    address: String,
    code: Zeroizing<String>,
    code_generation: usize,
    activity_page: usize,
    filters: JobFilters,
    expanded: std::collections::HashSet<crabfarm::proto::NodeId>,
    blocks: Vec<Block>,
    dialog_blocks: Vec<Block>,
    status: text_editor::Content,
    wake: wake::Gate,
    #[cfg(windows)]
    tray: Option<crate::tray::Tray>,
}

impl Dashboard {
    fn with_state(state: State, window: window::Id) -> Self {
        let wake = wake::Gate {
            deadline: std::sync::Arc::new(std::sync::Mutex::new(None)),
            worker: state.wake_signal(),
            tray: Default::default(),
        };
        let mut this = Self {
            state,
            window,
            active: true,
            #[cfg(windows)]
            system_dark: system_theme::is_dark(),
            #[cfg(not(windows))]
            system_dark: false,
            project: String::new(),
            cache_destination: String::new(),
            cache_mode: crabfarm::cache_admin::ChangeMode::Migrate,
            diagnostic_details: false,
            advanced_setup: false,
            search: String::new(),
            name: String::new(),
            address: String::new(),
            code: Zeroizing::new(String::new()),
            code_generation: 0,
            activity_page: 0,
            filters: JobFilters::default(),
            expanded: Default::default(),
            blocks: vec![],
            dialog_blocks: vec![],
            status: text_editor::Content::new(),
            wake,
            #[cfg(windows)]
            tray: None,
        };
        this.rebuild();
        this
    }

    fn selected_repository(&self) -> Option<std::path::PathBuf> {
        let path = self.project.trim();
        (!path.is_empty()).then(|| path.into())
    }

    pub(crate) fn settings() -> iced::Settings {
        style::settings()
    }

    pub(crate) fn boot() -> (Self, Task<Message>) {
        let (id, open) = window::open(window::Settings {
            size: iced::Size::new(1080., 760.),
            min_size: Some(iced::Size::new(640., 520.)),
            position: window::Position::Centered,
            exit_on_close_request: false,
            icon: window::icon::from_rgba(include_bytes!("../../icons/tray.rgba").to_vec(), 32, 32)
                .ok(),
            ..Default::default()
        });
        let open = open.map(Message::Opened);
        #[cfg(not(windows))]
        let open = Task::batch([open, iced::system::theme().map(Message::SystemTheme)]);
        (
            Self::with_state(State::new(Worker::spawn(backend::execute)), id),
            open,
        )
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
                self.state.tab == Tab::Cache && self.state.dialog.is_none(),
            );
        }
        Subscription::batch([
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
                #[cfg(windows)]
                {
                    self.tray = crate::tray::Tray::new(self.wake.tray.clone());
                    crate::diagnostics::event(if self.tray.is_some() {
                        "tray_ready"
                    } else {
                        "tray_unavailable"
                    });
                    if self.tray.is_some() {
                        return self.sync_minimize_to_tray();
                    }
                }
                Task::none()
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
                        #[cfg(windows)]
                        if crate::model::hide_to_tray(self.tray.is_some(), false) {
                            crate::diagnostics::event("hide_to_tray");
                            self.active = false;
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
                #[allow(unused_mut)] // Only the Windows tray adds window tasks.
                let mut tasks = Vec::new();
                #[cfg(windows)]
                while let Some(action) = self.tray.as_ref().and_then(|t| t.take_action()) {
                    match action {
                        crate::tray::TrayAction::Quit => {
                            crate::diagnostics::event("tray_quit");
                            self.tray = None;
                            return iced::exit();
                        }
                        crate::tray::TrayAction::Refresh => self.state.send(Request::Snapshot),
                        crate::tray::TrayAction::Page(tab) => {
                            self.tray_page(tab);
                            tasks.push(self.restore());
                        }
                        crate::tray::TrayAction::Open => tasks.push(self.restore()),
                    }
                }
                #[cfg(windows)]
                let previous_minimize_to_tray = self.state.minimize_to_tray;
                let changed = self.state.tick(
                    self.active,
                    self.state.tab == Tab::Cache && self.state.dialog.is_none(),
                );
                #[cfg(windows)]
                if previous_minimize_to_tray != self.state.minimize_to_tray {
                    tasks.push(self.sync_minimize_to_tray());
                }
                if changed || !tasks.is_empty() {
                    if self.name.is_empty()
                        && self.state.dialog.is_none()
                        && let Some(s) = &self.state.snapshot
                    {
                        self.name = s.settings.node_name.clone();
                    }
                    self.rebuild();
                }
                return Task::batch(tasks);
            }
            Message::Act(action) => self.act(action),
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
                        Input::Project if self.state.dialog.is_none() => {
                            if self.project != value.as_str() {
                                self.state.reset_checks();
                                self.project = value.to_string();
                                changed = true;
                            }
                        }
                        Input::Search if self.state.dialog.is_none() => {
                            self.search = value.to_string();
                            self.activity_page = 0;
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
                    self.state.reset_checks();
                    self.project = path;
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
                if let Some(Block::Text { content, .. }) = blocks.get_mut(index)
                    && !action.is_edit()
                {
                    content.perform(action);
                }
                return Task::none();
            }
            Message::Cell(index, cell, action) => {
                if self.state.dialog.is_none()
                    && !action.is_edit()
                    && let Some(Block::JobRow(cells)) = self.blocks.get_mut(index)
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

    #[cfg(windows)]
    fn tray_page(&mut self, tab: Tab) {
        // A tray shortcut changes only the underlying page, never dialog state.
        self.state.tab = tab;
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

    #[cfg(windows)]
    fn restore(&mut self) -> Task<Message> {
        crate::diagnostics::event("restore_from_tray");
        self.active = true;
        Task::batch([
            window::set_mode(self.window, window::Mode::Windowed),
            window::minimize(self.window, false),
            window::gain_focus(self.window),
        ])
    }

    fn act(&mut self, action: Action) -> Task<Message> {
        let dialog_action = matches!(
            action,
            Action::CloseDialog
                | Action::Submit
                | Action::Stop
                | Action::Restart
                | Action::GenerateInvite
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
                    | Action::CloseDialog
                    | Action::RevealInvite
                    | Action::CopyInvite
                    | Action::Theme(_)
                    | Action::Accent(_)
                    | Action::DiagnosticDetails
                    | Action::AdvancedSetup
                    | Action::PeerDetails(_)
                    | Action::ActivityPage(_)
                    | Action::Destination(_)
                    | Action::Status(_)
                    | Action::ClearFilters
            )
        {
            return Task::none();
        }
        match action {
            Action::Tab(tab) => self.state.tab = tab,
            Action::PeerDetails(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
            }
            Action::ActivityPage(page) => self.activity_page = page,
            Action::Destination(filter) => {
                self.filters.destination = filter;
                self.activity_page = 0;
            }
            Action::Status(filter) => {
                self.filters.status = filter;
                self.activity_page = 0;
            }
            Action::ClearFilters => {
                self.filters = Default::default();
                self.search.clear();
                self.activity_page = 0;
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
            Action::Setup => return self.open_dialog(Dialog::Setup),
            Action::JoinFarm => return self.open_dialog(Dialog::JoinFarm),
            Action::Invite => return self.open_dialog(Dialog::Invite),
            Action::NodeControl => return self.open_dialog(Dialog::NodeControl),
            Action::Confirm(c) => return self.open_dialog(Dialog::Confirm(c)),
            Action::RouteEnable(enabled) => return self.open_dialog(Dialog::RouteEnable(enabled)),
            Action::CloseDialog => self.close_dialog(),
            Action::Submit => {
                self.submit_dialog();
            }
            Action::Start => self.state.send(Request::Start),
            Action::Maintenance => {
                let path = self.selected_repository();
                if self.state.try_send(Request::Maintenance(path)) {
                    self.state.maintenance_message = "Running maintenance…".into();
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
            Action::DiagnosticDetails => self.diagnostic_details = !self.diagnostic_details,
            Action::AdvancedSetup => self.advanced_setup = !self.advanced_setup,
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
            Action::Diagnostics => {
                if self
                    .state
                    .try_send(Request::Diagnostics(self.selected_repository()))
                {
                    self.state.maintenance_message = "Checking setup…".into();
                }
            }
            Action::GenerateInvite => {
                if matches!(self.state.dialog, Some(Dialog::Invite))
                    && self
                        .state
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.in_farm && s.can_invite)
                {
                    self.state.send(Request::Invite(self.address.clone()));
                }
            }
            Action::RevealInvite => self.state.reveal = !self.state.reveal,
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
