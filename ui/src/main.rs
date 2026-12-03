#![cfg_attr(windows, windows_subsystem = "windows")]
mod activity;
mod backend;
#[cfg(test)]
mod build_channel;
mod dashboard;
#[cfg(windows)]
mod minimize_to_tray;
mod model;
mod state;
#[cfg(windows)]
mod tray;
mod worker;

use dashboard::Dashboard;

fn main() -> iced::Result {
    iced::daemon(Dashboard::boot, Dashboard::update, Dashboard::view)
        .title(Dashboard::title)
        .theme(Dashboard::theme)
        .subscription(Dashboard::subscription)
        .run()
}
