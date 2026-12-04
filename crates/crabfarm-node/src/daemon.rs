//! Running the node as a process: shared by `crabfarm node` and `crabfarmd`
//! (the console-less binary the autostart and the installer use), plus the
//! clean stop (`crabfarm node --stop`).

use crate::{config, node};
use anyhow::Context;

/// Run the node in this process until Ctrl-C or a stop request. A second node
/// on the same data directory is refused before anything else is touched.
pub fn run_node() -> anyhow::Result<()> {
    let data_dir = config::data_dir()?;
    // First, before logging, the job sweep or any port: a second node on
    // the same directory must not touch anything of the first (CF-19).
    let lock = node::NodeLock::acquire(&data_dir)?;
    node::init_logging(&data_dir);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("start async runtime")?;
    rt.block_on(async {
        let token = tokio_util::sync::CancellationToken::new();
        let t2 = token.clone();
        tokio::spawn(async move {
            handle_shutdown_signal(&t2, tokio::signal::ctrl_c().await);
        });
        node::run(data_dir, token, lock).await
    })
}

/// Best effort: tell the user why the node did not start, in the node log
/// (a console-less process has no other place) and on stderr.
pub fn log_startup_failure(message: &str) {
    use std::io::Write;
    eprintln!("crabfarmd: {message}");
    let Ok(data_dir) = config::data_dir() else {
        return;
    };
    let logs = data_dir.join("logs");
    if std::fs::create_dir_all(&logs).is_err() {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join("node.log"))
    {
        let _ = writeln!(f, "crabfarmd: could not start: {message}");
    }
}

/// A console-less daemon may have no Ctrl-C listener. Only an actual signal
/// requests shutdown; authenticated IPC remains available when registration fails.
fn handle_shutdown_signal(
    token: &tokio_util::sync::CancellationToken,
    signal: std::io::Result<()>,
) {
    match signal {
        Ok(()) => {
            tracing::info!("Ctrl-C received; requesting shutdown");
            token.cancel();
        }
        Err(error) => {
            tracing::warn!("Ctrl-C listener unavailable; the node remains running: {error}");
        }
    }
}

#[cfg(test)]
mod tests;
