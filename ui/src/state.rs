//! Framework-independent companion state. Blocking operations never run in rendering.
use crate::backend::{self, Reply, Request, Snapshot};
use crate::model::{Tab, ThemeChoice};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

pub(crate) enum Failure {
    Snapshot,
    Operation,
}

pub(crate) type WorkerReply = Result<Reply, Failure>;

#[derive(Clone, Copy)]
pub enum Dialog {
    Setup,
    Invite,
    Confirm(Confirmation),
}

#[derive(Clone, Copy)]
pub enum Confirmation {
    Stop,
    ClearCache,
    Startup(bool),
}

pub struct State {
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
    sender: SyncSender<Request>,
    receiver: Receiver<WorkerReply>,
    last_poll: Instant,
    invite_expires: Option<Instant>,
}

impl State {
    pub fn new() -> Self {
        let (sender, requests) = mpsc::sync_channel(1);
        let (results, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(request) = requests.recv() {
                let failure = if matches!(request, Request::Snapshot) {
                    Failure::Snapshot
                } else {
                    Failure::Operation
                };
                // Arbitrary errors may contain paths or secrets: never log/render them.
                if results
                    .send(backend::execute(request).map_err(|_| failure))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut state = Self::from_channels(sender, receiver);
        state.send(Request::Snapshot);
        state
    }

    fn from_channels(sender: SyncSender<Request>, receiver: Receiver<WorkerReply>) -> Self {
        Self {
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
            sender,
            receiver,
            last_poll: Instant::now(),
            invite_expires: None,
        }
    }

    /// No worker, filesystem, IPC, service, or node actions in headless fixtures.
    #[cfg(test)]
    pub fn for_test() -> (Self, Receiver<Request>, mpsc::Sender<WorkerReply>) {
        let (sender, requests) = mpsc::sync_channel(1);
        let (replies, receiver) = mpsc::channel();
        (Self::from_channels(sender, receiver), requests, replies)
    }

    pub fn send(&mut self, request: Request) {
        if !self.busy && self.sender.try_send(request).is_ok() {
            self.busy = true;
        }
    }

    /// Returns whether visible state changed; also polls when the window is active.
    pub fn tick(&mut self, active: bool) -> bool {
        let mut changed = false;
        while let Ok(reply) = self.receiver.try_recv() {
            changed = true;
            self.busy = false;
            self.last_poll = Instant::now();
            match reply {
                Ok(Reply::Snapshot(s)) => self.snapshot = Some(s),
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
                Err(failure) => {
                    if matches!(failure, Failure::Snapshot) {
                        self.snapshot = None;
                    }
                    self.message =
                        "Operation failed. Run crabfarm doctor for setup details.".into();
                }
            }
        }
        if self
            .invite_expires
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.clear_invite();
            changed = true;
        }
        if !self.busy && active && self.last_poll.elapsed() >= Duration::from_secs(3) {
            self.send(Request::Snapshot);
            changed = true;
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
            Self::Stop => "Stop node?",
            Self::ClearCache => "Clear local cache?",
            Self::Startup(true) => "Enable startup?",
            Self::Startup(false) => "Disable startup?",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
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
            Self::Stop => Request::Stop,
            Self::ClearCache => Request::ClearCache,
            Self::Startup(on) => Request::Startup(on),
        }
    }
}
