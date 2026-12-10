//! Desktop tray actions shared by the native and StatusNotifier adapters.
use crate::model::Tab;

const OPEN_LABEL: &str = "Open Crabfarm UI";

fn status_label(running: bool) -> &'static str {
    if running {
        "Status: Running"
    } else {
        "Status: Stopped"
    }
}

fn quit_label(running: bool) -> &'static str {
    if running {
        "Quit app (keep node running)"
    } else {
        "Quit app (node stopped)"
    }
}

#[derive(Clone, Copy)]
pub enum TrayAction {
    Open,
    Page(Tab),
    Refresh,
    Quit,
    #[cfg(any(target_os = "linux", test))]
    Availability(bool),
}

#[cfg(any(windows, target_os = "macos"))]
mod native;
#[cfg(any(windows, target_os = "macos"))]
pub use native::Tray;

// Compile the Linux service in every desktop test harness as well.
#[cfg_attr(all(test, not(target_os = "linux")), allow(dead_code))]
#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Tray;
