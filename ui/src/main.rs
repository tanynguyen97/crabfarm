#![cfg_attr(windows, windows_subsystem = "windows")]
mod activity;
mod backend;
#[cfg(test)]
mod build_channel;
mod dashboard;
mod diagnostics;
#[cfg(windows)]
mod minimize_to_tray;
mod model;
mod state;
#[cfg(windows)]
mod tray;
mod worker;

use dashboard::Dashboard;

fn main() -> std::process::ExitCode {
    diagnostics::init();
    let result = iced::daemon(Dashboard::boot, Dashboard::update, Dashboard::view)
        .settings(Dashboard::settings())
        .title(Dashboard::title)
        .theme(Dashboard::theme)
        .subscription(Dashboard::subscription)
        .run();
    let event = match &result {
        Ok(()) => "clean_exit exit_code=0",
        Err(iced::Error::ExecutorCreationFailed(_)) => "runtime_error kind=executor exit_code=1",
        Err(iced::Error::WindowCreationFailed(_)) => "runtime_error kind=window exit_code=1",
        Err(iced::Error::GraphicsCreationFailed(_)) => "runtime_error kind=graphics exit_code=1",
    };
    diagnostics::event(event);
    if result.is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
