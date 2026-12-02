//! Framework-independent companion state. Blocking operations never run in rendering.
use crate::backend::{Reply, Request, Snapshot};
use crate::model::{Tab, ThemeChoice};
pub(crate) use crate::worker::Failure;
use crate::worker::Worker;
#[cfg(test)]
pub(crate) use crate::worker::WorkerReply;
use std::sync::mpsc::{TryRecvError, TrySendError};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy)]
pub enum Dialog {
    RouteEnable(bool),
    Setup,
    JoinFarm,
    JoinFarmConfirm,
    Invite,
    Confirm(Confirmation),
}

#[derive(Clone, Copy)]
pub enum Confirmation {
    RouteInstall(bool),
    Stop,
    ClearCache,
    Startup(bool),
}

pub struct State {
    pub routing: Option<crabfarm::route::Status>,
    pub tab: Tab,
    pub theme: ThemeChoice,
    pub snapshot: Option<Box<Snapshot>>,
    pub cache: Option<crabfarm::ccache::DiskUsage>,
    pub findings: Vec<crabfarm::doctor::Finding>,
    pub busy: bool,
    pub message: String,
    pub dialog: Option<Dialog>,
    pub invite: Zeroizing<String>,
    pub reveal: bool,
    pub job_history: crate::activity::History,
    pub sampled_at: Instant,
    worker: Worker,
    worker_available: bool,
    background_poll: bool,
    accept_invite: bool,
    last_poll: Instant,
    invite_expires: Option<Instant>,
}

impl State {
    pub fn new(worker: Worker) -> Self {
        let mut state = Self::with_worker(worker);
        state.send(Request::Snapshot);
        state
    }

    fn with_worker(worker: Worker) -> Self {
        Self {
            routing: None,
            tab: Tab::Overview,
            theme: ThemeChoice::System,
            snapshot: None,
            cache: None,
            findings: vec![],
            busy: false,
            message: String::new(),
            dialog: None,
            invite: Zeroizing::new(String::new()),
            reveal: false,
            job_history: Default::default(),
            sampled_at: Instant::now(),
            worker,
            worker_available: true,
            background_poll: false,
            accept_invite: false,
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

    pub fn send(&mut self, request: Request) {
        self.try_send(request);
    }

    /// A dialog must retain its inputs until the worker accepts its request.
    pub fn try_send(&mut self, request: Request) -> bool {
        if self.busy {
            return false;
        }
        if self.background_poll && matches!(request, Request::Snapshot) {
            return true;
        }
        let invite = matches!(request, Request::Invite(_));
        match self.worker.try_send(request) {
            Ok(()) => {
                self.busy = true;
                self.accept_invite = invite;
                true
            }
            Err(TrySendError::Full(_)) => {
                self.message = "Another operation is queued. Try again.".into();
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                self.worker_disconnected();
                false
            }
        }
    }

    fn worker_disconnected(&mut self) {
        self.worker_available = false;
        self.busy = false;
        self.background_poll = false;
        self.accept_invite = false;
        self.snapshot = None;
        self.job_history.clear();
        self.message = "Background worker stopped. Restart the companion to try again.".into();
    }

    /// Returns whether visible state changed; also polls when the window is active.
    pub fn tick(&mut self, active: bool) -> bool {
        self.tick_at(active, Instant::now())
    }

    fn tick_at(&mut self, active: bool, now: Instant) -> bool {
        let mut changed = false;
        loop {
            let reply = match self.worker.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.busy || self.background_poll {
                        self.worker_disconnected();
                        changed = true;
                    }
                    break;
                }
            };
            changed = true;
            let background = std::mem::take(&mut self.background_poll);
            if !background {
                self.busy = false;
            }
            self.last_poll = now;
            let accept_invite = !background && std::mem::take(&mut self.accept_invite);
            match reply {
                Ok(Reply::Route(status)) => {
                    self.message = status.summary().into();
                    self.routing = Some(status);
                }
                Ok(Reply::RouteMessage(message)) => {
                    self.message = message;
                    self.routing = None;
                }
                Ok(Reply::Snapshot(s)) => {
                    if let Some(local) = &s.local {
                        self.job_history.record(
                            now,
                            crate::activity::Counts {
                                local: s.counter("running_local"),
                                remote: s.counter("running_remote"),
                                serving: u64::from(local.slots_busy),
                            },
                        );
                    } else {
                        self.job_history.clear();
                    }
                    self.sampled_at = now;
                    self.snapshot = Some(s);
                }
                Ok(Reply::Cache(usage)) => self.cache = Some(usage),
                Ok(Reply::Diagnostics(findings)) => self.findings = findings,
                Ok(Reply::Invite(code)) => {
                    if accept_invite && matches!(self.dialog, Some(Dialog::Invite)) {
                        self.invite = code;
                        self.invite_expires = Some(now + Duration::from_secs(600));
                        self.reveal = false;
                    }
                }
                Ok(Reply::Done(message)) => {
                    self.message = message.into();
                    self.cache = None;
                    self.send(Request::Snapshot);
                }
                Err(failure) => {
                    if matches!(failure, Failure::Snapshot) {
                        self.snapshot = None;
                        self.job_history.clear();
                    }
                    self.message =
                        "Operation failed. Run crabfarm doctor for setup details.".into();
                    if matches!(failure, Failure::JoinFarm) {
                        self.snapshot = None;
                        self.job_history.clear();
                        self.message = "Joining failed. Check the code and that the inviting node is running. If the old farm was left, its identity is backed up under left-farms. Refresh status before retrying.".into();
                        self.send(Request::Snapshot);
                    }
                }
            }
        }
        if self.invite_expires.is_some_and(|deadline| now >= deadline) {
            self.clear_invite();
            changed = true;
        }
        if self.worker_available
            && !self.busy
            && !self.background_poll
            && active
            && now.saturating_duration_since(self.last_poll) >= Duration::from_secs(3)
        {
            if self.try_send(Request::Snapshot) {
                self.busy = false;
                self.background_poll = true;
            } else {
                changed = true;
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
        self.accept_invite = false;
        self.clear_invite();
    }

    fn clear_invite(&mut self) {
        self.invite.zeroize();
        self.invite_expires = None;
        self.reveal = false;
    }
}

impl Confirmation {
    pub fn title(self) -> &'static str {
        match self {
            Self::RouteInstall(true) => "Install Cargo dispatcher?",
            Self::RouteInstall(false) => "Remove Cargo dispatcher?",
            Self::Stop => "Stop node?",
            Self::ClearCache => "Clear local cache?",
            Self::Startup(true) => "Enable startup?",
            Self::Startup(false) => "Disable startup?",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::RouteInstall(true) => {
                "Install a Cargo dispatcher without replacing Rustup? On Windows this prepends its directory to your user PATH. On macOS/Linux it prints a PATH setup line; no shell profile is edited. Repositories remain disabled until you opt them in. Restart terminals and this app, then check routing."
            }
            Self::RouteInstall(false) => {
                "Remove the dispatcher and its Windows user PATH entry? Repository registrations are retained. On macOS/Linux remove the PATH line you added."
            }
            Self::Stop => "Stop this node? Active work may fall back locally.",
            Self::ClearCache => {
                "Delete cached compile results on this machine? Other machines are unaffected."
            }
            Self::Startup(true) => {
                "Install per-user node startup at sign-in? This also starts the node now."
            }
            Self::Startup(false) => "Remove the per-user node startup entry?",
        }
    }

    pub fn request(self) -> Request {
        match self {
            Self::RouteInstall(enabled) => Request::RouteInstall(enabled),
            Self::Stop => Request::Stop,
            Self::ClearCache => Request::ClearCache,
            Self::Startup(on) => Request::Startup(on),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_join_refreshes_membership_without_exposing_backend_errors() {
        let (mut state, requests, replies) = State::for_test();
        state.send(Request::JoinFarm {
            name: "fixture".into(),
            code: "secret".to_string().into(),
        });
        assert!(matches!(requests.try_recv(), Ok(Request::JoinFarm { .. })));
        replies.send(Err(Failure::JoinFarm)).unwrap();
        state.tick(false);
        assert!(state.snapshot.is_none());
        assert!(state.message.contains("left-farms"));
        assert!(!state.message.contains("secret"));
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    }

    #[test]
    fn background_poll_keeps_controls_available_and_preserves_queued_action() {
        let (mut state, requests, replies) = State::for_test();
        let now = state.last_poll;
        state.message = "Ready".into();
        state.tick_at(true, now + Duration::from_secs(3));
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        assert!(!state.busy, "automatic refresh must not disable controls");
        assert_eq!(state.message, "Ready");
        assert!(state.try_send(Request::Snapshot));
        assert!(requests.try_recv().is_err(), "refresh should coalesce");
        assert!(state.try_send(Request::Stop));
        assert!(matches!(requests.try_recv(), Ok(Request::Stop)));
        replies.send(Err(Failure::Snapshot)).unwrap();
        state.tick_at(false, now + Duration::from_secs(4));
        assert!(state.busy, "poll reply must not complete the queued action");
        replies.send(Err(Failure::Operation)).unwrap();
        state.tick_at(false, now + Duration::from_secs(5));
        assert!(!state.busy);
    }

    #[test]
    fn polling_is_focus_gated_rate_limited_and_serialized() {
        let (mut state, requests, replies) = State::for_test();
        let now = state.last_poll;
        assert!(!state.tick_at(true, now + Duration::from_secs(2)));
        assert!(!state.tick_at(false, now + Duration::from_secs(3)));
        assert!(requests.try_recv().is_err());
        assert!(!state.tick_at(true, now + Duration::from_secs(3)));
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        assert!(!state.busy);
        assert!(!state.tick_at(true, now + Duration::from_secs(4)));
        assert!(requests.try_recv().is_err());
        replies.send(Err(Failure::Snapshot)).unwrap();
        assert!(state.tick_at(true, now + Duration::from_secs(5)));
        assert!(!state.busy);
        assert!(requests.try_recv().is_err());
        assert!(!state.tick_at(true, now + Duration::from_secs(8)));
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    }

    #[test]
    fn invite_expiry_clears_secret_and_reveal_even_while_inactive() {
        let (mut state, requests, replies) = State::for_test();
        let now = state.last_poll;
        state.dialog = Some(Dialog::Invite);
        assert!(state.try_send(Request::Invite("fixture:47070".into())));
        assert!(matches!(requests.try_recv(), Ok(Request::Invite(_))));
        replies
            .send(Ok(Reply::Invite("fixture-code".to_string().into())))
            .unwrap();
        assert!(state.tick_at(false, now));
        state.reveal = true;
        assert!(!state.tick_at(false, now + Duration::from_secs(599)));
        assert!(!state.invite.is_empty());
        assert!(state.tick_at(false, now + Duration::from_secs(600)));
        assert!(state.invite.is_empty());
        assert!(!state.reveal);
        assert!(state.invite_expires.is_none());
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn completed_mutation_refreshes_snapshot_once() {
        let (mut state, requests, replies) = State::for_test();
        assert!(state.try_send(Request::ClearCache));
        assert!(matches!(requests.try_recv(), Ok(Request::ClearCache)));
        replies.send(Ok(Reply::Done("Fixture complete."))).unwrap();
        assert!(state.tick(false));
        assert_eq!(state.message, "Fixture complete.");
        assert!(state.busy);
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn worker_exit_releases_busy_state_and_stops_polling() {
        let (mut state, requests, replies) = State::for_test();
        let now = state.last_poll;
        state.send(Request::Diagnostics);
        assert!(matches!(requests.try_recv(), Ok(Request::Diagnostics)));
        drop(replies);
        assert!(state.tick_at(true, now));
        assert!(!state.busy);
        assert!(!state.message.is_empty());
        assert!(!state.tick_at(true, now + Duration::from_secs(10)));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn worker_exit_during_silent_poll_clears_readiness_and_stops_polling() {
        let (mut state, requests, replies) = State::for_test();
        let now = state.last_poll;
        assert!(!state.tick_at(true, now + Duration::from_secs(3)));
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        assert!(!state.busy);
        drop(replies);
        assert!(state.tick_at(true, now + Duration::from_secs(4)));
        assert!(!state.background_poll);
        assert!(!state.worker_available);
        assert!(!state.message.is_empty());
        assert!(!state.tick_at(true, now + Duration::from_secs(10)));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn full_queue_reports_rejection_without_marking_busy() {
        let (mut state, _requests, _replies) = State::for_test();
        assert!(state.worker.try_send(Request::Snapshot).is_ok());
        assert!(!state.try_send(Request::Cache));
        assert!(!state.busy);
        assert!(!state.message.is_empty());
    }
}
