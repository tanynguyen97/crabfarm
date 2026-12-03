//! Window controller: owns input entities, dispatches actions and drives updates.
mod dialogs;
#[cfg(test)]
#[path = "tests.rs"]
mod headless_tests;
mod text;
mod view;

#[cfg(test)]
pub(crate) use view::tab_icon;

#[cfg(windows)]
use crate::tray;
use crate::{
    activity::{DestinationFilter, JobFilters, StatusFilter},
    backend::{self, Request},
    model::{Tab, ThemeChoice},
    state::{Confirmation, Dialog, State},
    worker::Worker,
};
use gpui_kit::component::{
    ActiveTheme, Theme, ThemeMode,
    input::{InputEvent, InputState},
};
use gpui_kit::*;
use std::time::Duration;

#[derive(Clone, Copy)]
enum Action {
    PeerDetails(crabfarm::proto::NodeId),
    RouteCheck,
    BrowseProject,
    RouteEnable(bool),
    Tab(Tab),
    ActivityPage(usize),
    JobDestination(DestinationFilter),
    JobStatus(StatusFilter),
    ClearJobFilters,
    Setup,
    JoinFarm,
    Start,
    Confirm(Confirmation),
    Invite,
    OpenCache,
    Diagnostics,
    Theme(ThemeChoice),
    BuildMode(crabfarm::config::BuildMode),
    CloseDialog,
    Submit,
    GenerateInvite,
    RevealInvite,
    CopyInvite,
}

pub(crate) struct Dashboard {
    text_focus: FocusHandle,
    text_index: std::cell::Cell<usize>,
    expanded_peers: std::collections::HashSet<crabfarm::proto::NodeId>,
    project: Entity<InputState>,
    state: State,
    activity_page: usize,
    job_filters: JobFilters,
    job_search: Entity<InputState>,
    name: Entity<InputState>,
    join_code: Option<Entity<InputState>>,
    address: Entity<InputState>,
    _task: Option<Task<()>>,
    #[cfg(windows)]
    tray: Option<tray::Tray>,
}

impl Dashboard {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Machine name"));
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("desktop.tailnet:47070"));
        let project = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Absolute path to a repository or worktree")
        });
        let job_search = Self::job_search(window, cx);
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
            text_focus: cx.focus_handle(),
            text_index: Default::default(),
            expanded_peers: Default::default(),
            project,
            state: State::new(Worker::spawn(backend::execute)),
            activity_page: 0,
            job_filters: Default::default(),
            job_search,
            name,
            join_code: None,
            address,
            _task: Some(task),
            #[cfg(windows)]
            tray,
        }
    }

    fn job_search(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search crate name…"));
        cx.subscribe_in(&input, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.activity_page = 0;
                cx.notify();
            }
        })
        .detach();
        input
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        while let Some(action) = self.tray.as_ref().and_then(|t| t.take_action()) {
            if matches!(action, tray::TrayAction::Quit) {
                self.tray = None;
                cx.quit();
                return;
            }
            self.tray_action(action, window, cx);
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
        let cache_visible = self.state.tab == Tab::Cache && self.state.dialog.is_none();
        if self.state.tick(window.is_window_active(), cache_visible) {
            cx.notify();
        }
    }

    #[cfg(windows)]
    fn tray_action(
        &mut self,
        action: tray::TrayAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            tray::TrayAction::Page(tab) => {
                self.state.tab = tab;
                tray::restore(window);
                cx.notify();
            }
            tray::TrayAction::Refresh => {
                self.state.send(Request::Snapshot);
                cx.notify();
            }
            tray::TrayAction::Open => tray::restore(window),
            // Quit is handled by tick before dispatching any UI actions.
            tray::TrayAction::Quit => {}
        }
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::PeerDetails(id) => {
                if !self.expanded_peers.remove(&id) {
                    self.expanded_peers.insert(id);
                }
            }
            Action::RouteCheck => {
                self.state.routing = None;
                self.state.send(Request::RouteCheck(
                    self.project.read(cx).value().trim().into(),
                ));
            }
            Action::BrowseProject => self.browse_project(window, cx),
            Action::RouteEnable(enabled) => {
                self.open_dialog(Dialog::RouteEnable(enabled), window, cx)
            }
            Action::ActivityPage(page) => self.activity_page = page,
            Action::JobDestination(destination) => {
                self.job_filters.destination = destination;
                self.activity_page = 0;
            }
            Action::JobStatus(status) => {
                self.job_filters.status = status;
                self.activity_page = 0;
            }
            Action::ClearJobFilters => {
                self.job_filters = Default::default();
                self.activity_page = 0;
                self.job_search
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Action::Tab(tab) => self.state.tab = tab,
            Action::Theme(theme) => self.state.theme = theme,
            Action::BuildMode(mode) => self.state.send(Request::BuildMode(mode)),
            Action::CloseDialog => self.close_dialog(window, cx),
            Action::Setup => self.open_dialog(Dialog::Setup, window, cx),
            Action::JoinFarm => self.open_dialog(Dialog::JoinFarm, window, cx),
            Action::Invite => self.open_dialog(Dialog::Invite, window, cx),
            Action::Confirm(confirmation) => {
                self.open_dialog(Dialog::Confirm(confirmation), window, cx)
            }
            Action::Start => self.state.send(Request::Start),
            Action::OpenCache => self.state.send(Request::OpenCache),
            Action::Diagnostics => self.state.send(Request::Diagnostics),
            Action::GenerateInvite => self
                .state
                .send(Request::Invite(self.address.read(cx).value().to_string())),
            Action::RevealInvite => self.state.reveal = !self.state.reveal,
            Action::CopyInvite => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.state.invite.to_string()))
            }
            Action::Submit => {
                self.submit_dialog(window, cx);
            }
        }
        self.tick(window, cx);
        cx.notify();
    }

    fn browse_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select repository or worktree folder".into()),
        });
        let project = self.project.clone();
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(mut paths))) = selection.await else {
                    return;
                };
                let Some(path) = paths.pop() else {
                    return;
                };
                project
                    .update_in(cx, |input, window, cx| {
                        input.set_value(path.display().to_string(), window, cx)
                    })
                    .ok();
            })
            .detach();
    }
}
