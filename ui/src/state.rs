//! Framework-independent companion state. Blocking operations never run in rendering.
use crate::backend::{Reply, Request, Snapshot};
use crate::model::{AccentChoice, Appearance, Tab, ThemeChoice};
pub(crate) use crate::worker::Failure;
use crate::worker::Worker;
#[cfg(test)]
pub(crate) use crate::worker::WorkerReply;
use std::sync::mpsc::{TryRecvError, TrySendError};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

/// How often the Cache page rescans the local cache while it is focused. The
/// scan walks the cache directory, so it stays off the three-second status
/// polling loop and runs silently instead of disabling controls.
const CACHE_REFRESH: Duration = Duration::from_secs(15);
const STATUS_NOTICE_DURATION: Duration = Duration::from_secs(8);
const STATUS_ERROR_DURATION: Duration = Duration::from_secs(15);
const CHECKS_NO_CHANGES: &str = "Checks complete. No changes made.";

#[derive(Clone, Copy)]
pub enum Dialog {
    RouteEnable(bool),
    Setup,
    JoinFarm,
    JoinFarmConfirm,
    ChangeCache,
    ChangeCacheConfirm,
    Invite,
    NodeControl,
    Confirm(Confirmation),
}

#[derive(Clone, Copy)]
pub enum Confirmation {
    RepositoryTest(usize, bool),
    RouteInstall(bool),
    ClearCache,
    Startup(bool),
    RepairStartup,
    AlignUserPath,
    InstallUpdate,
}

#[derive(Clone, Copy)]
enum RequestContext {
    Foreground {
        invite_generation: Option<u64>,
    },
    SetupCheck {
        message: &'static str,
        repository: bool,
    },
    Dispatcher,
    Status,
    Cache,
    AppearanceSave,
    RoutingStatus(u64),
}

#[derive(Default)]
pub struct CheckReport {
    pub findings: Vec<crabfarm::doctor::Finding>,
    pub checked: bool,
    pub maintenance_message: String,
    pub startup_message: Option<&'static str>,
    pub user_path_message: Option<&'static str>,
}

impl CheckReport {
    pub fn issues(&self) -> usize {
        self.findings
            .iter()
            .filter(|finding| finding.level >= crabfarm::doctor::Level::Warn)
            .count()
    }
}

pub struct State {
    testing_repository: Option<std::path::PathBuf>,
    pub repository_tests: std::collections::HashMap<std::path::PathBuf, &'static str>,
    pub routing: Option<crabfarm::route::Status>,
    pub enabling_routing: bool,
    routing_repository: Option<std::path::PathBuf>,
    routing_generation: u64,
    routing_pending: bool,
    routing_poll: bool,
    pub tab: Tab,
    pub theme: ThemeChoice,
    pub accent: AccentChoice,
    pub minimize_to_tray: bool,
    pub auto_install_updates: bool,
    pending_appearance: Option<Appearance>,
    appearance_loaded: bool,
    pub snapshot: Option<Box<Snapshot>>,
    pub cache: Option<crabfarm::ccache::DiskUsage>,
    /// When the cache was last scanned; `None` means never, so opening the
    /// page measures it at once instead of waiting for the next interval.
    cache_sampled_at: Option<Instant>,
    pub machine_checks: CheckReport,
    pub repository_checks: CheckReport,
    pub dispatcher_message: String,
    pub busy: bool,
    pub message: String,
    status_expires: Option<Instant>,
    status_progress: bool,
    node_starting: Option<bool>,
    /// A UI open requests one fresh node check; regular polling never restarts it.
    auto_start_node: bool,
    pub dialog: Option<Dialog>,
    pub invite: Zeroizing<String>,
    pub reveal: bool,
    pub job_history: crate::activity::History,
    pub sampled_at: Instant,
    pub machine_tests: std::collections::HashMap<
        (crabfarm::proto::NodeId, bool),
        (crabfarm::proto::MachineTestOutcome, u64),
    >,
    pub testing_machine: Option<(crabfarm::proto::NodeId, bool)>,
    worker: Worker,
    worker_available: bool,
    background_poll: bool,
    cache_poll: bool,
    requests: std::collections::VecDeque<RequestContext>,
    dialog_generation: u64,
    appearance_save: bool,
    last_poll: Instant,
    invite_expires: Option<Instant>,
}

impl State {
    pub(crate) fn wake_signal(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.worker.wake_signal()
    }

    pub(crate) fn next_wake(&self, active: bool, cache_visible: bool) -> Option<Instant> {
        let mut deadline = self.invite_expires;
        if let Some(status) = self.status_expires {
            deadline = Some(deadline.map_or(status, |d| d.min(status)));
        }
        if self.worker_available
            && self.appearance_loaded
            && self.pending_appearance.is_some()
            && !self.busy
            && !self.background_poll
            && !self.routing_poll
            && !self.cache_poll
            && !self.appearance_save
        {
            deadline = Some(Instant::now());
        }
        if self.routing_pending
            && self.worker_available
            && !self.busy
            && !self.background_poll
            && !self.routing_poll
            && !self.cache_poll
            && !self.appearance_save
        {
            deadline = Some(Instant::now());
        }
        if self.worker_available
            && !self.busy
            && !self.background_poll
            && !self.routing_poll
            && !self.appearance_save
        {
            let poll = self.last_poll + Duration::from_secs(3);
            deadline = Some(deadline.map_or(poll, |d| d.min(poll)));
            if active && cache_visible && !self.cache_poll {
                let cache = self
                    .cache_sampled_at
                    .map_or_else(Instant::now, |at| at + CACHE_REFRESH);
                deadline = Some(deadline.map_or(cache, |d| d.min(cache)));
            }
        }
        deadline
    }
    pub fn new(worker: Worker) -> Self {
        let mut state = Self::with_worker(worker);
        state.appearance_loaded = false;
        state.auto_start_node = true;
        state.send(Request::LoadAppearance);
        state
    }

    fn with_worker(worker: Worker) -> Self {
        Self {
            testing_repository: None,
            repository_tests: Default::default(),
            routing: None,
            enabling_routing: false,
            routing_repository: None,
            routing_generation: 0,
            routing_pending: false,
            routing_poll: false,
            tab: Tab::Overview,
            theme: ThemeChoice::System,
            accent: AccentChoice::default(),
            minimize_to_tray: false,
            auto_install_updates: false,
            pending_appearance: None,
            appearance_loaded: true,
            snapshot: None,
            cache: None,
            cache_sampled_at: None,
            machine_checks: CheckReport::default(),
            repository_checks: CheckReport::default(),
            dispatcher_message: String::new(),
            busy: false,
            message: String::new(),
            status_expires: None,
            status_progress: false,
            node_starting: None,
            auto_start_node: false,
            dialog: None,
            invite: Zeroizing::new(String::new()),
            reveal: false,
            job_history: Default::default(),
            sampled_at: Instant::now(),
            machine_tests: Default::default(),
            testing_machine: None,
            worker,
            worker_available: true,
            background_poll: false,
            cache_poll: false,
            requests: Default::default(),
            dialog_generation: 0,
            appearance_save: false,
            last_poll: Instant::now(),
            invite_expires: None,
        }
    }

    /// No worker, filesystem, IPC, service, or node actions in headless fixtures.
    #[cfg(test)]
    pub fn for_test() -> (
        Self,
        std::sync::mpsc::Receiver<Request>,
        std::sync::mpsc::Sender<WorkerReply>,
    ) {
        let (worker, requests, replies) = Worker::for_test();
        (Self::with_worker(worker), requests, replies)
    }

    pub fn appearance_changed(&mut self) {
        self.pending_appearance = Some(Appearance {
            theme: self.theme,
            accent: self.accent,
            minimize_to_tray: self.minimize_to_tray,
            auto_install_updates: self.auto_install_updates,
        });
    }

    pub fn can_change_auto_install_updates(&self) -> bool {
        self.appearance_loaded && self.worker_available
    }

    pub fn set_auto_install_updates(&mut self, enabled: bool) {
        if self.can_change_auto_install_updates() {
            self.auto_install_updates = enabled;
            self.appearance_changed();
        }
    }

    pub fn auto_install_updates_ready(&self) -> bool {
        // Give the worker a chance to save the opt-in before an update relaunches the UI.
        self.auto_install_updates && self.pending_appearance.is_none() && !self.appearance_save
    }

    pub fn routing_loading(&self) -> bool {
        self.routing_pending || self.routing_poll
    }

    pub fn check_progress(&self, for_repository: bool) -> Option<&'static str> {
        self.requests.iter().find_map(|context| match context {
            RequestContext::SetupCheck {
                message,
                repository,
            } if *repository == for_repository => Some(*message),
            _ => None,
        })
    }

    pub fn select_repository(&mut self, path: Option<std::path::PathBuf>) {
        self.reset_checks();
        self.routing_repository = path;
        self.routing_generation = self.routing_generation.wrapping_add(1);
        self.routing_pending = self.worker_available && self.routing_repository.is_some();
    }

    fn reset_checks(&mut self) {
        self.routing = None;
        self.repository_checks = CheckReport::default();
    }

    pub(crate) fn set_message(&mut self, message: impl Into<String>, now: Instant) {
        self.message = message.into();
        self.status_expires = (!self.message.is_empty()).then_some(now + STATUS_NOTICE_DURATION);
        self.status_progress = false;
        self.node_starting = None;
    }

    pub(crate) fn set_progress_message(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.status_expires = None;
        self.status_progress = true;
        self.node_starting = None;
    }

    /// Explicitly opening the UI (including an existing tray instance) requests
    /// one fresh observation. Defer while a dialog or foreground action is active.
    pub fn ui_opened(&mut self) {
        if self.node_starting.is_none() {
            self.auto_start_node = true;
            if !self.busy && self.dialog.is_none() {
                self.send(Request::Snapshot);
            }
        }
    }

    pub fn send(&mut self, request: Request) {
        self.try_send(request);
    }

    /// A dialog must retain its inputs until the worker accepts its request.
    pub fn try_send(&mut self, request: Request) -> bool {
        if self.busy {
            return false;
        }
        if self.background_poll && matches!(request, Request::Snapshot | Request::ActivitySnapshot)
        {
            return true;
        }
        if self.cache_poll && matches!(request, Request::Cache) {
            return true;
        }
        let overrides_auto_start = matches!(
            request,
            Request::Start
                | Request::Stop
                | Request::Restart
                | Request::Setup { .. }
                | Request::JoinFarm { .. }
        );
        let enabling_routing = matches!(request, Request::RouteEnable { enabled: true, .. });
        let invite = matches!(request, Request::Invite(_));
        let dispatcher = matches!(request, Request::RouteInstall(_));
        let repository = matches!(
            request,
            Request::Diagnostics(Some(_)) | Request::Maintenance(Some(_))
        );
        let check_progress = match request {
            Request::Diagnostics(_) => Some("Checking setup…"),
            Request::Maintenance(_) => Some("Running maintenance…"),
            _ => None,
        };
        let appearance_save = matches!(request, Request::SaveAppearance(_));
        let repository_test = match &request {
            Request::RepositoryTest { path, .. } => Some(path.clone()),
            _ => None,
        };
        match self.worker.try_send(request) {
            Ok(()) => {
                if overrides_auto_start {
                    self.auto_start_node = false;
                }
                if let Some(path) = repository_test {
                    self.repository_tests.remove(&path);
                    self.testing_repository = Some(path);
                    self.set_progress_message("Running repository test… (120-second check limit)");
                }
                let context = if appearance_save {
                    self.appearance_save = true;
                    RequestContext::AppearanceSave
                } else {
                    self.busy = true;
                    self.enabling_routing = enabling_routing;
                    if let Some(progress) = check_progress {
                        RequestContext::SetupCheck {
                            message: progress,
                            repository,
                        }
                    } else if dispatcher {
                        self.dispatcher_message = "Updating dispatcher…".into();
                        RequestContext::Dispatcher
                    } else {
                        RequestContext::Foreground {
                            invite_generation: invite.then_some(self.dialog_generation),
                        }
                    }
                };
                self.requests.push_back(context);
                true
            }
            Err(TrySendError::Full(_)) => {
                self.set_error_message("Another operation is queued. Try again.", Instant::now());
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                self.worker_disconnected(Instant::now());
                false
            }
        }
    }

    fn worker_disconnected(&mut self, now: Instant) {
        self.testing_repository = None;
        self.testing_machine = None;
        self.machine_tests.clear();
        self.worker_available = false;
        self.routing_pending = false;
        self.routing = None;
        self.busy = false;
        self.background_poll = false;
        self.routing_poll = false;
        self.enabling_routing = false;
        self.cache_poll = false;
        self.requests.clear();
        self.appearance_save = false;
        self.snapshot = None;
        self.job_history.clear();
        self.set_error_message(
            "Background worker stopped. Restart the companion to try again.",
            now,
        );
    }

    /// Returns whether visible state changed; also polls status in the background.
    /// Job history is requested only while the Activity page is in use.
    /// `cache_visible` is true while the Cache page is shown, which enables the
    /// fixed-cadence cache scan.
    pub fn tick(&mut self, active: bool, cache_visible: bool) -> bool {
        self.tick_at(active, cache_visible, Instant::now())
    }

    fn tick_at(&mut self, active: bool, cache_visible: bool, now: Instant) -> bool {
        let mut changed = false;
        loop {
            let reply = match self.worker.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.busy
                        || self.background_poll
                        || self.routing_poll
                        || self.cache_poll
                        || self.appearance_save
                    {
                        self.worker_disconnected(now);
                        changed = true;
                    }
                    break;
                }
            };
            changed = true;
            let context = self
                .requests
                .pop_front()
                .unwrap_or(RequestContext::Foreground {
                    invite_generation: None,
                });
            let routing_poll = matches!(context, RequestContext::RoutingStatus(_));
            if routing_poll {
                self.routing_poll = false;
            }
            let current_routing = matches!(context, RequestContext::RoutingStatus(generation) if generation == self.routing_generation);
            let background = matches!(context, RequestContext::Status);
            let cache_poll = matches!(context, RequestContext::Cache);
            if background {
                self.background_poll = false;
            }
            if cache_poll {
                self.cache_poll = false;
            }
            let appearance_save = matches!(context, RequestContext::AppearanceSave);
            if appearance_save {
                self.appearance_save = false;
            }
            if !background && !cache_poll && !appearance_save && !routing_poll {
                self.busy = false;
                if self.status_progress {
                    // Every foreground reply ends the progress notice, even if
                    // that reply has no replacement text of its own.
                    self.set_message(self.message.clone(), now);
                }
            }
            if !cache_poll && !appearance_save && !routing_poll {
                // Cache scans and preference saves must not delay the next status poll.
                self.last_poll = now;
            }
            let accept_invite = matches!(context, RequestContext::Foreground { invite_generation: Some(generation) } if generation == self.dialog_generation);
            let repository_check = matches!(
                context,
                RequestContext::SetupCheck {
                    repository: true,
                    ..
                }
            );
            let report = if repository_check {
                &mut self.repository_checks
            } else {
                &mut self.machine_checks
            };
            match reply {
                Err(Failure::RepositoryTest) => {
                    let message = "Repository test failed, timed out, or could not clean up. Check the installed compiler, library target, offline dependencies and node status. No remote success was recorded.";
                    if let Some(path) = self.testing_repository.take() {
                        self.repository_tests.insert(path, message);
                    }
                    self.set_error_message(message, now);
                }
                Err(Failure::RepositoryTestIssue(message)) => {
                    if let Some(path) = self.testing_repository.take() {
                        self.repository_tests.insert(path, message);
                    }
                    self.set_error_message(message, now);
                }
                Ok(Reply::RepositoryTest { path, message }) => {
                    self.testing_repository = None;
                    self.repository_tests.insert(path, message);
                    self.set_message(message, now);
                    self.send(Request::Snapshot);
                }
                Ok(Reply::Appearance(value)) => {
                    if self.pending_appearance.is_none() {
                        self.theme = value.theme;
                        self.accent = value.accent;
                        self.minimize_to_tray = value.minimize_to_tray;
                    }
                    self.auto_install_updates = value.auto_install_updates;
                    if let Some(pending) = &mut self.pending_appearance {
                        pending.auto_install_updates = value.auto_install_updates;
                    }
                    self.appearance_loaded = true;
                    self.send(Request::Snapshot);
                }
                Ok(Reply::AppearanceSaved) => {}
                Ok(Reply::MachineTest {
                    peer,
                    reverse,
                    outcome,
                    elapsed_ms,
                }) => {
                    self.testing_machine = None;
                    self.machine_tests
                        .insert((peer, reverse), (outcome, elapsed_ms));
                    self.set_message("Machine test complete. Results are shown on Machines.", now);
                    self.send(Request::Snapshot);
                }
                Ok(Reply::MachineTestUnavailable) | Err(Failure::MachineTest) => {
                    self.testing_machine = None;
                    self.set_error_message(
                        "Could not read the machine test result. Check node status and retry.",
                        now,
                    );
                }
                Ok(Reply::RoutingStatus(status)) => {
                    if current_routing {
                        self.routing = Some(status);
                    }
                }
                Ok(Reply::Route(status)) => {
                    self.enabling_routing = false;
                    self.reset_checks();
                    self.set_message(status.summary(), now);
                    if let Some(repository) = self.snapshot.as_mut().and_then(|snapshot| {
                        snapshot.repositories.iter_mut().find(|repository| {
                            Some(&repository.path) == self.routing_repository.as_ref()
                        })
                    }) {
                        repository.enabled = status.registered;
                        repository.coordinator = status.coordinator.clone();
                        repository.available = status.common_dir.is_some();
                    }
                    self.routing = Some(status);
                }
                Ok(Reply::RouteMessage(message)) => {
                    let had_repository_checks = self.repository_checks.checked;
                    self.reset_checks();
                    self.machine_checks = CheckReport::default();
                    if had_repository_checks {
                        self.repository_checks
                            .maintenance_message
                            .clone_from(&message);
                    }
                    self.dispatcher_message.clone_from(&message);
                    self.set_message(message, now);
                    self.routing_pending = self.routing_repository.is_some();
                }
                Ok(Reply::RouteDispatcherBlocked(message)) => {
                    self.dispatcher_message.clone_from(&message);
                    self.set_error_message(message, now);
                }
                Ok(Reply::Snapshot(s)) => {
                    let try_start = self.auto_start_node && !self.busy && self.dialog.is_none();
                    if try_start {
                        self.auto_start_node = false;
                    }
                    self.routing_pending = self.routing_repository.is_some();
                    if s.readiness() == crabfarm::daemon::Readiness::Ready
                        && let Some(restart) = self.node_starting
                    {
                        self.set_message(
                            if restart {
                                "Node restarted."
                            } else {
                                "Node started."
                            },
                            now,
                        );
                    }
                    if let Some(local) = &s.local {
                        if !self.job_history.replace_peaks(now, &s.counters) {
                            self.job_history.record(
                                now,
                                crate::activity::Counts {
                                    local: s.counter("running_local"),
                                    remote: s.counter("running_remote"),
                                    serving: u64::from(local.slots_busy),
                                },
                            );
                        }
                    } else {
                        self.job_history.clear();
                    }
                    if self
                        .snapshot
                        .as_ref()
                        .and_then(|old| old.local.as_ref())
                        .map(|s| s.node_id)
                        != s.local.as_ref().map(|s| s.node_id)
                    {
                        self.machine_tests.clear();
                    }
                    self.sampled_at = now;
                    self.snapshot = Some(s);
                    if try_start
                        && self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.in_farm && !s.running)
                    {
                        self.set_progress_message("Starting node...");
                        self.send(Request::Start);
                    }
                }
                Ok(Reply::Cache(usage)) => {
                    self.cache = Some(usage);
                    self.cache_sampled_at = Some(now);
                }
                Ok(Reply::Cleared(usage)) => {
                    self.cache = Some(usage);
                    self.cache_sampled_at = Some(now);
                    self.set_message("Local compile cache cleared.", now);
                }
                Ok(Reply::Message(message)) => self.set_message(message, now),
                Ok(Reply::UserPathAligned(message)) => {
                    for report in [&mut self.machine_checks, &mut self.repository_checks] {
                        if report.findings.iter().any(|f| f.can_align_user_path) {
                            report.user_path_message = Some(message);
                            if report.maintenance_message == CHECKS_NO_CHANGES {
                                report.maintenance_message = "Setup updated.".into();
                            }
                        }
                    }
                    self.set_message(message, now);
                }
                Ok(Reply::Diagnostics { findings, routing }) => {
                    report.findings = findings;
                    if repository_check {
                        self.routing = routing;
                    }
                    report.checked = true;
                    report.startup_message = None;
                    report.user_path_message = None;
                    report.maintenance_message = CHECKS_NO_CHANGES.into();
                }
                Ok(Reply::Maintenance(result)) => {
                    report.findings = result.findings;
                    if repository_check {
                        self.routing = result.routing;
                    }
                    report.checked = true;
                    report.startup_message = None;
                    report.user_path_message = None;
                    if result.blocked {
                        report.maintenance_message = "Maintenance stopped · another Crabfarm install is on PATH · no changes made. See setup details.".into();
                        let message = report.maintenance_message.clone();
                        self.set_error_message(message, now);
                    } else {
                        report.maintenance_message = format!(
                            "Maintenance complete · {} fixes applied · {} repairs failed",
                            result.repaired, result.failed
                        );
                        let message = report.maintenance_message.clone();
                        self.set_message(message, now);
                        self.send(Request::Snapshot);
                    }
                }
                Ok(Reply::Invite(code)) => {
                    if accept_invite && matches!(self.dialog, Some(Dialog::Invite)) {
                        self.invite = code;
                        self.invite_expires = Some(now + Duration::from_secs(600));
                        self.reveal = false;
                    }
                }
                Ok(Reply::NodeStarting { restart }) => {
                    self.set_message(
                        if restart {
                            "Node restart requested."
                        } else {
                            "Node start requested."
                        },
                        now,
                    );
                    self.node_starting = Some(restart);
                    self.status_expires = Some(now + crabfarm::daemon::START_CONFIRM_TIMEOUT);
                    self.send(Request::Snapshot);
                }
                Ok(Reply::StartupConfigured(enabled)) => {
                    if let Some(snapshot) = self.snapshot.as_mut() {
                        snapshot.autostart = Ok(enabled);
                    }
                    for report in [&mut self.machine_checks, &mut self.repository_checks] {
                        let before = report.findings.len();
                        report
                            .findings
                            .retain(|f| f.fix != Some(crabfarm::doctor::Fix::RepairAutostart));
                        if report.findings.len() != before {
                            report.startup_message = Some(
                                "Startup repaired. The sign-in entry now points to this install.",
                            );
                            if report.maintenance_message == CHECKS_NO_CHANGES {
                                report.maintenance_message = "Setup updated.".into();
                            }
                        }
                    }
                    self.set_message("Startup configuration updated.", now);
                    self.send(Request::Snapshot);
                }
                Ok(Reply::Done(message)) => {
                    self.set_message(message, now);
                    self.cache = None;
                    self.cache_sampled_at = None;
                    self.send(Request::Snapshot);
                }
                Err(Failure::LoadAppearance) => {
                    self.appearance_loaded = true;
                    self.send(Request::Snapshot);
                }
                Err(Failure::SaveAppearance) => {
                    self.set_error_message(
                        "UI preferences apply now, but could not be saved. Choose them again to retry.",
                        now,
                    );
                }
                Err(Failure::RoutingStatus) => {
                    if current_routing {
                        self.routing = None;
                    }
                }
                Err(Failure::RouteEnable) => {
                    self.enabling_routing = false;
                    let message = "Could not update repository routing. Check that the repository is available and Crabfarm's data folder is writable, then retry.";
                    self.repository_checks = CheckReport {
                        maintenance_message: message.into(),
                        ..Default::default()
                    };
                    self.set_error_message(message, now);
                }
                Err(Failure::Maintenance | Failure::Diagnostics) => {
                    *report = CheckReport::default();
                    if repository_check {
                        self.routing = None;
                    }
                    report.maintenance_message = if repository_check {
                        "Could not finish. Check the repository folder and Crabfarm installation, then retry."
                    } else {
                        "Could not finish. Check the Crabfarm installation, then retry."
                    }.into();
                    let message = report.maintenance_message.clone();
                    self.set_error_message(message, now);
                }
                Err(_) if matches!(context, RequestContext::Dispatcher) => {
                    self.dispatcher_message = "Could not update the Cargo dispatcher. Check the Crabfarm installation and retry.".into();
                    self.set_error_message(self.dispatcher_message.clone(), now);
                }
                Err(failure) => {
                    if cache_poll {
                        // A silent background scan must not replace the status
                        // message; retry after the normal interval.
                        self.cache_sampled_at = Some(now);
                        continue;
                    }
                    if matches!(failure, Failure::Snapshot) {
                        self.snapshot = None;
                        self.job_history.clear();
                    }
                    if background
                        || (matches!(failure, Failure::Snapshot) && self.node_starting.is_some())
                    {
                        continue;
                    }
                    self.set_error_message(
                        "Operation failed. Run crabfarm doctor for setup details.",
                        now,
                    );
                    if matches!(failure, Failure::CacheLocation) {
                        self.set_error_message("Cache folder change failed. Stop the node and choose an empty, writable folder outside the current cache and node data. The original cache and saved location are unchanged; the destination may contain a verified copy.", now);
                    }
                    if matches!(failure, Failure::JoinFarm) {
                        self.snapshot = None;
                        self.job_history.clear();
                        self.set_error_message("Joining failed. Check the code and that the inviting node is running. If the old farm was left, its identity is backed up under left-farms.", now);
                        self.send(Request::Snapshot);
                    }
                }
            }
        }
        if self.appearance_loaded
            && !self.busy
            && !self.background_poll
            && !self.routing_poll
            && !self.cache_poll
            && !self.appearance_save
            && let Some(value) = self.pending_appearance
            && self.try_send(Request::SaveAppearance(value))
        {
            self.pending_appearance = None;
        }
        if self.invite_expires.is_some_and(|deadline| now >= deadline) {
            self.clear_invite();
            changed = true;
        }
        if self.status_expires.is_some_and(|deadline| now >= deadline) {
            if self.node_starting.is_some() {
                self.set_error_message(
                    "Node startup was not confirmed. Check node status or run crabfarm doctor.",
                    now,
                );
            } else {
                self.message.clear();
                self.status_expires = None;
            }
            changed = true;
        }
        if self.worker_available
            && !self.busy
            && !self.background_poll
            && !self.routing_poll
            && !self.appearance_save
            && now.saturating_duration_since(self.last_poll) >= Duration::from_secs(3)
        {
            let request = if active && self.tab == Tab::Activity && self.dialog.is_none() {
                Request::ActivitySnapshot
            } else {
                Request::Snapshot
            };
            if self.try_send(request) {
                self.busy = false;
                self.background_poll = true;
                *self.requests.back_mut().expect("accepted poll") = RequestContext::Status;
            } else {
                changed = true;
            }
        }
        if self.worker_available
            && !self.busy
            && !self.background_poll
            && !self.routing_poll
            && !self.cache_poll
            && !self.appearance_save
            && self.routing_pending
            && let Some(path) = self.routing_repository.clone()
            && self.worker.try_send(Request::RouteStatus(path)).is_ok()
        {
            self.routing_pending = false;
            self.routing_poll = true;
            self.requests
                .push_back(RequestContext::RoutingStatus(self.routing_generation));
        }
        if self.worker_available
            && !self.busy
            && !self.background_poll
            && !self.routing_poll
            && !self.cache_poll
            && !self.appearance_save
            && active
            && cache_visible
            && self
                .cache_sampled_at
                .is_none_or(|at| now.saturating_duration_since(at) >= CACHE_REFRESH)
        {
            // Silent like a status poll: a full queue is skipped, never reported.
            if self.worker.try_send(Request::Cache).is_ok() {
                self.cache_poll = true;
                self.requests.push_back(RequestContext::Cache);
            }
        }
        changed
    }

    pub fn counter(&self, name: &str) -> u64 {
        self.snapshot.as_ref().map_or(0, |s| s.counter(name))
    }

    pub fn overview(&self) -> crate::model::Overview {
        let live = self.snapshot.as_ref().is_some_and(|s| s.local.is_some());
        let peers: Vec<_> = self
            .snapshot
            .as_ref()
            .map(|s| {
                s.peers
                    .iter()
                    .map(|(info, status)| s.peer(info, status.as_ref()))
                    .collect()
            })
            .unwrap_or_default();
        crate::model::overview(&peers, live)
    }

    pub fn close_dialog(&mut self) {
        self.dialog = None;
        self.dialog_generation = self.dialog_generation.wrapping_add(1);
        self.clear_invite();
    }

    fn clear_invite(&mut self) {
        self.invite.zeroize();
        self.invite_expires = None;
        self.reveal = false;
    }

    pub(crate) fn set_error_message(&mut self, message: impl Into<String>, now: Instant) {
        self.message = message.into();
        self.status_expires = (!self.message.is_empty()).then_some(now + STATUS_ERROR_DURATION);
        self.status_progress = false;
        self.node_starting = None;
    }
}

impl Confirmation {
    pub fn title(self) -> &'static str {
        match self {
            Self::RepositoryTest(_, _) => "Run repository test?",
            Self::RouteInstall(true) => "Install Cargo dispatcher?",
            Self::RouteInstall(false) => "Remove Cargo dispatcher?",
            Self::ClearCache => "Clear local cache?",
            Self::Startup(true) => "Enable startup?",
            Self::Startup(false) => "Disable startup?",
            Self::RepairStartup => "Repair Crabfarm startup?",
            Self::AlignUserPath => "Use this Crabfarm install on PATH?",
            Self::InstallUpdate => "Stop node and install update?",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::RepositoryTest(_, true) => {
                "Create a temporary detached Git worktree with a tiny no-std demo and check it through Crabfarm? Only the generated worktree and outputs are removed. Requires an existing commit and installed compiler. No remote success is inferred from local fallback."
            }
            Self::RepositoryTest(_, false) => {
                "Run a check in this trusted repository? Cargo.toml takes priority and runs a locked, offline Cargo check through Crabfarm. Otherwise, package.json runs its npm check (or test) script locally with installed dependencies. The check has a 120-second limit. Scripts can write files in the checkout or access the network."
            }
            Self::RouteInstall(true) => {
                "Install a Cargo dispatcher without replacing Rustup? On Windows this prepends its directory to your user PATH. On macOS/Linux it prints a PATH setup line; no shell profile is edited. This adds only cargo, not the crabfarm command: use crabfarm path add for that. Repositories remain disabled until you opt them in. Restart terminals and this app, then check routing."
            }
            Self::RouteInstall(false) => {
                "Remove the dispatcher and its Windows user PATH entry? Repository registrations are retained. On macOS/Linux remove the PATH line you added."
            }
            Self::ClearCache => {
                "Delete cached compile results on this machine? Other machines are unaffected."
            }
            Self::Startup(true) => {
                "Install per-user node startup at sign-in? This also starts the node now."
            }
            Self::Startup(false) => "Remove the per-user node startup entry?",
            Self::RepairStartup => {
                "Replace the sign-in startup entry for the other Crabfarm install with this app's install? This can also start the node now."
            }
            Self::AlignUserPath => {
                "Update Windows user PATH so it prefers the crabfarm command next to this app? This does not remove any other install or edit system PATH. Reopen this app and any terminals afterward."
            }
            Self::InstallUpdate => {
                "The node will stop now so the update can be installed. Active builds may fall back locally. The node and UI will restart automatically when the update finishes."
            }
        }
    }

    pub fn request(self) -> Request {
        match self {
            Self::RepositoryTest(_, _) => unreachable!("repository tests require a captured path"),
            Self::RouteInstall(enabled) => Request::RouteInstall(enabled),
            Self::ClearCache => Request::ClearCache,
            Self::Startup(on) => Request::Startup(on),
            Self::RepairStartup => Request::Startup(true),
            Self::AlignUserPath => Request::AlignUserPath,
            Self::InstallUpdate => Request::Stop,
        }
    }
}

#[cfg(test)]
mod tests;
