//! Independent update transport: release requests never block farm polling.
use crabfarm::update::{self, Release, UpdateOutcome, UpdateProgress};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

pub(super) const RELEASES_URL: &str = "https://github.com/tanynguyen97/crabfarm/releases";

#[cfg(windows)]
pub(super) fn open_releases() -> anyhow::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let url: Vec<u16> = RELEASES_URL.encode_utf16().chain(Some(0)).collect();
    // The fixed HTTPS URL is opened with the user's default browser.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    anyhow::ensure!((result as isize) > 32, "could not open release notes");
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn open_releases() -> anyhow::Result<()> {
    use std::process::{Command, Stdio};

    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut command = Command::new(program);
    command
        .arg(RELEASES_URL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crabfarm::proctree::no_window(&mut command);
    command.spawn()?;
    Ok(())
}

enum Event {
    Checked(anyhow::Result<Option<Release>>),
    Progress(UpdateProgress),
    Installed(anyhow::Result<UpdateOutcome>),
}

pub(super) struct Updates {
    receiver: Option<Receiver<Event>>,
    release: Option<Release>,
    next_check: Instant,
    last_checked: Option<u64>,
    message: String,
    restart: bool,
    installing: bool,
    auto_install: bool,
    auto_restart: bool,
    supported: bool,
    retry_auto_at: Instant,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            receiver: None,
            release: None,
            next_check: Instant::now(),
            last_checked: None,
            message: "Updates have not been checked.".into(),
            restart: false,
            installing: false,
            auto_install: false,
            auto_restart: false,
            supported: Self::supported(),
            retry_auto_at: Instant::now(),
        }
    }
}

impl Updates {
    pub(super) fn supported() -> bool {
        env!("CRABFARM_BUILD_CHANNEL") == "stable" && update::desktop_supported()
    }

    pub(super) fn busy(&self) -> bool {
        self.receiver.is_some()
    }

    pub(super) fn enabled(&self) -> bool {
        self.supported
    }

    pub(super) fn installing(&self) -> bool {
        self.installing
    }

    pub(super) fn auto_install(&self) -> bool {
        self.auto_install
    }

    pub(super) fn set_auto_install(&mut self, enabled: bool) {
        self.auto_install = enabled && self.supported;
    }

    pub(super) fn auto_retry_ready(&self) -> bool {
        Instant::now() >= self.retry_auto_at
    }

    pub(super) fn can_install(&self) -> bool {
        self.supported && self.release.is_some() && !self.busy() && !self.restart
    }

    pub(super) fn message(&self) -> &str {
        &self.message
    }

    pub(super) fn last_checked(&self) -> Option<u64> {
        self.last_checked
    }

    pub(super) fn restart(&self) -> bool {
        self.restart
    }

    pub(super) fn should_auto_restart(&self) -> bool {
        self.restart && self.auto_restart
    }

    pub(super) fn check(&mut self) {
        if self.busy() || self.restart {
            return;
        }
        crate::diagnostics::event("update_check_started");
        self.next_check = Instant::now() + Duration::from_secs(6 * 60 * 60);
        self.message = "Checking for updates…".into();
        self.release = None;
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        std::thread::spawn(move || {
            let _ = sender.send(Event::Checked(update::check_desktop()));
        });
    }

    pub(super) fn install(&mut self, stop_running_node: bool) {
        self.start_install(stop_running_node, false);
    }

    pub(super) fn install_automatic(&mut self) {
        self.start_install(false, true);
    }

    fn start_install(&mut self, stop_running_node: bool, automatic: bool) {
        if !self.supported || !self.can_install() {
            return;
        }
        let Some(release) = self.release.take() else {
            return;
        };
        crate::diagnostics::event(if automatic {
            "update_install_started mode=automatic"
        } else {
            "update_install_started mode=manual"
        });
        self.message = "Preparing update…".into();
        if automatic {
            self.release = Some(release.clone());
        }
        self.installing = true;
        self.auto_restart = true;
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        std::thread::spawn(move || {
            let progress = |p| {
                let _ = sender.send(Event::Progress(p));
            };
            let result = if automatic {
                update::apply_desktop_automatic(&release, progress)
            } else {
                update::apply_desktop(&release, stop_running_node, progress)
            };
            let _ = sender.send(Event::Installed(result));
        });
    }

    pub(super) fn tick(&mut self) -> bool {
        self.tick_with_log(crate::diagnostics::event)
    }

    fn tick_with_log(&mut self, mut log: impl FnMut(&'static str)) -> bool {
        let mut changed = false;
        while let Some(receiver) = &self.receiver {
            match receiver.try_recv() {
                Ok(Event::Checked(result)) => {
                    self.receiver = None;
                    self.last_checked =
                        Some(time::OffsetDateTime::now_utc().unix_timestamp().max(0) as u64);
                    self.message = match result {
                        Ok(Some(release)) => {
                            log("update_check_finished outcome=available");
                            let message = format!("Version {} is available.", release.version);
                            self.release = Some(release);
                            message
                        }
                        Ok(None) => {
                            log("update_check_finished outcome=current");
                            "Congrats, you're up to date!".into()
                        }
                        Err(_) => {
                            log("update_check_finished outcome=failed");
                            "Could not check for updates. Try again.".into()
                        }
                    };
                }
                Ok(Event::Progress(stage)) => {
                    self.message = match stage {
                        UpdateProgress::Downloading {
                            received,
                            total: Some(total),
                        } if total > 0 => format!(
                            "Downloading… {}%",
                            (received.saturating_mul(100) / total).min(100)
                        ),
                        UpdateProgress::Downloading { received, .. } => {
                            format!("Downloading… {} KiB", received / 1024)
                        }
                        UpdateProgress::Verifying => "Verifying download…".into(),
                        UpdateProgress::Installing => {
                            "Installing update. Keep this window open.".into()
                        }
                        UpdateProgress::Restarting => "Restarting node…".into(),
                    };
                }
                Ok(Event::Installed(result)) => {
                    self.receiver = None;
                    self.installing = false;
                    if !matches!(&result, Ok(UpdateOutcome::Deferred)) {
                        self.auto_install = false;
                        self.release = None;
                    }
                    self.message = match result {
                        Ok(UpdateOutcome::Deferred) => {
                            log("update_install_finished outcome=deferred");
                            self.retry_auto_at = Instant::now() + Duration::from_secs(30);
                            "Update waiting for the node to be idle.".into()
                        }
                        Ok(UpdateOutcome::Installed) => {
                            log("update_install_finished outcome=installed");
                            self.restart = true;
                            "Update installed. Restart crabfarm to use the new version.".into()
                        }
                        Ok(UpdateOutcome::NodeNotReady) => {
                            log("update_install_finished outcome=node_not_ready");
                            self.restart = true;
                            "Installed, but node startup was not confirmed. Restart and check status.".into()
                        }
                        Err(_) => {
                            log("update_install_finished outcome=failed");
                            "Update failed. Finish builds, ensure the node is stopped, and retry. Recovery files may be retained in the data folder.".into()
                        }
                    };
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    log(if self.installing {
                        "update_install_finished outcome=worker_disconnected"
                    } else {
                        "update_check_finished outcome=worker_disconnected"
                    });
                    self.receiver = None;
                    self.installing = false;
                    self.auto_install = false;
                    self.message = "Update worker stopped unexpectedly.".into();
                }
            }
            changed = true;
        }
        if !self.busy() && !self.restart && Instant::now() >= self.next_check && self.supported {
            self.check();
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests;
