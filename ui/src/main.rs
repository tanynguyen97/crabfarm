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
pub(crate) static RESTART_UPDATED_UI: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn main() -> std::process::ExitCode {
    let original_exe = std::env::current_exe();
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
    if result.is_ok() && RESTART_UPDATED_UI.load(std::sync::atomic::Ordering::Relaxed) {
        // Windows setup can rename a running executable aside. Resolve the
        // original installed name rather than relaunching the renamed image.
        let restart = original_exe.and_then(|exe| {
            let path = exe.with_file_name(format!("crabfarm-ui{}", std::env::consts::EXE_SUFFIX));
            std::process::Command::new(path).spawn()
        });
        if restart.is_err() {
            diagnostics::event("updated_ui_restart_failed");
            return std::process::ExitCode::FAILURE;
        }
    }
    if result.is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
