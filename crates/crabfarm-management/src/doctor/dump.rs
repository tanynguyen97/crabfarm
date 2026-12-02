//! Read-only diagnostic dump data and command orchestration.

mod collect;
mod render;

pub use collect::{gather_dump, tail_log};
pub use render::render_dump;

use super::Facts;
use crate::config;
use crate::proto::PeerInfo;
use render::format_bytes;
use std::path::{Path, PathBuf};

/// Default number of trailing lines of `node.log` included in `crabfarm doctor --dump`.
pub const DEFAULT_DUMP_LOG_LINES: usize = 200;
/// Maximum bytes read from the tail of `node.log` during `--dump`.
pub const MAX_DUMP_LOG_BYTES: usize = 256 * 1024;
/// Maximum `env_forward.toml` crates listed individually in `--dump`.
const MAX_DUMP_ENV_FORWARD_CRATES: usize = 32;

/// Non-secret cargo/crabfarm configuration variables inspected by `--dump`.
const DUMP_ENV_VARS: [&str; 8] = [
    "RUSTC_WRAPPER",
    "CARGO_BUILD_RUSTC_WRAPPER",
    "CRABFARM_INNER_WRAPPER",
    "CARGO_BUILD_JOBS",
    "CARGO_INCREMENTAL",
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_TARGET_DIR",
    "CRABFARM_LOG",
];

#[derive(Debug, Clone, Default)]
pub struct CargoConfigSummary {
    pub file: PathBuf,
    pub rustc_wrapper: Option<String>,
    pub jobs: Option<String>,
}

#[derive(Debug)]
pub struct DiskSummary {
    pub short_farm_id: Option<String>,
    pub node_id_short: Option<String>,
    pub listen_addr: Option<String>,
    pub ipc_port: Option<u16>,
    pub unresponsive_remaining_secs: Option<u64>,
    pub peers_book: Result<Vec<PeerInfo>, String>,
    pub depgraph_entries: usize,
    pub ccache_usage: crate::ccache::DiskUsage,
    pub env_forward: std::collections::BTreeMap<String, Vec<String>>,
    pub auto_toolchains: Option<Vec<String>>,
}

#[derive(Debug, Default)]
pub struct LogTail {
    pub path: PathBuf,
    pub exists: bool,
    pub total_bytes: u64,
    pub lines: Vec<String>,
    pub truncated_by_bytes: bool,
}

pub struct DumpData {
    pub version: String,
    pub proto_version: u16,
    pub os: String,
    pub arch: String,
    pub now_unix: u64,
    pub data_dir: PathBuf,
    pub crabfarm_home_env: Option<String>,
    pub cwd: PathBuf,
    pub facts: Facts,
    pub config_source: String,
    pub config: config::Config,
    pub env_vars: Vec<(String, Option<String>)>,
    pub global_cargo_config: Option<CargoConfigSummary>,
    pub project_cargo_jobs: Option<(String, PathBuf)>,
    pub disk: DiskSummary,
    pub log_tail: LogTail,
}

/// Run `crabfarm doctor --dump` (write to `out_path` or stdout).
pub fn run_dump(out_path: Option<&Path>, log_lines: usize) -> anyhow::Result<i32> {
    let data_dir = config::data_dir()?;
    let data = gather_dump(&data_dir, log_lines)?;
    let report = render_dump(&data);
    match out_path {
        Some(path) => {
            std::fs::write(path, &report)
                .map_err(|e| anyhow::anyhow!("write {}: {e}", path.display()))?;
            println!(
                "Wrote diagnostic dump ({}) to {}",
                format_bytes(report.len() as u64),
                path.display()
            );
        }
        None => {
            print!("{report}");
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests;
