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
mod tray;
mod worker;

use dashboard::Dashboard;
pub(crate) static RESTART_UPDATED_UI: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn main() -> std::process::ExitCode {
    let original_exe = std::env::current_exe();
    diagnostics::init();
    // An installation that is being removed first takes its other files; a
    // launch that starts just before that (autostart, a shortcut) must not
    // keep the uninstaller from removing the folder.
    if original_exe
        .as_ref()
        .is_ok_and(|exe| !exe.with_file_name("crabfarm.exe").is_file())
    {
        diagnostics::event("install_removed_exit exit_code=0");
        return std::process::ExitCode::SUCCESS;
    }
    let instance = match original_exe.as_ref().ok().and_then(|exe| {
        crabfarm::config::data_dir()
            .and_then(|home| crabfarm::ui::Instance::acquire_or_notify(&home, exe))
            .ok()
    }) {
        Some(Some(instance)) => std::sync::Arc::new(instance),
        Some(None) => {
            diagnostics::event("existing_ui_open_requested");
            diagnostics::event("clean_exit exit_code=0");
            return std::process::ExitCode::SUCCESS;
        }
        None => {
            diagnostics::event("ui_instance_start_failed");
            return std::process::ExitCode::FAILURE;
        }
    };
    let boot_instance = instance.clone();
    let start_in_tray = std::env::args_os().any(|arg| arg == "--tray");
    let result = iced::daemon(
        move || Dashboard::boot(boot_instance.clone(), start_in_tray),
        Dashboard::update,
        Dashboard::view,
    )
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
    // Release ownership before spawning the updated UI. Otherwise its launch
    // would notify this exiting process instead of opening a replacement.
    drop(instance);
    if result.is_ok() && RESTART_UPDATED_UI.load(std::sync::atomic::Ordering::Relaxed) {
        // Windows setup can rename a running executable aside. Resolve the
        // original installed name rather than relaunching the renamed image.
        let restart = original_exe.and_then(|exe| {
            let path = exe.with_file_name(format!("crabfarm-ui{}", std::env::consts::EXE_SUFFIX));
            crabfarm::ui::launch(&path).map_err(std::io::Error::other)
        });
        if restart.is_err() {
            diagnostics::event("updated_ui_restart_failed");
            return std::process::ExitCode::FAILURE;
        }
        diagnostics::event("updated_ui_relaunch_spawned");
    }
    if result.is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
