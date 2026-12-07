use super::Reply;
use crabfarm::{daemon, farm, service};

pub(super) fn start(dir: &std::path::Path) -> anyhow::Result<Reply> {
    anyhow::ensure!(farm::has_identity(dir), "no farm");
    if !daemon::node_running(dir) {
        let target = service::current_target()?;
        daemon::request_start(dir, &target.daemon)?;
    }
    Ok(Reply::NodeStarting { restart: false })
}
pub(super) fn stop(dir: &std::path::Path) -> anyhow::Result<Reply> {
    daemon::stop_node(dir, daemon::STOP_TIMEOUT)?;
    Ok(Reply::Done("Node stopped."))
}
pub(super) fn restart(dir: &std::path::Path) -> anyhow::Result<Reply> {
    stop(dir)?;
    start(dir)?;
    Ok(Reply::NodeStarting { restart: true })
}
pub(super) fn startup(dir: &std::path::Path, enabled: bool) -> anyhow::Result<Reply> {
    with_startup_home(
        service::autostart_covers_data_dir(std::env::var_os("CRABFARM_HOME").as_deref()),
        || {
            let target = service::current_target()?;
            let mut host = service::RealHost::new(dir.to_path_buf());
            service::set_autostart(&mut host, &target, enabled)?;
            Ok(Reply::StartupConfigured(enabled))
        },
    )
}

/// Process-only homes represent independent nodes, not the sign-in startup entry.
/// Inject the operation so the guard can be checked without touching the OS.
pub(super) fn with_startup_home<T>(
    covered: bool,
    operation: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    anyhow::ensure!(covered, "data home differs from sign-in home");
    operation()
}
