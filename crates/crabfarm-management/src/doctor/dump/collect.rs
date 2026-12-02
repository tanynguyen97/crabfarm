//! Bounded, read-only collection of non-secret diagnostic state.

use super::super::{cargo_home, gather};
use super::{
    CargoConfigSummary, DUMP_ENV_VARS, DiskSummary, DumpData, LogTail, MAX_DUMP_LOG_BYTES,
};
use crate::{config, farm, ipc};
use std::path::{Path, PathBuf};

fn read_cargo_config_summary(dir: &Path) -> Option<CargoConfigSummary> {
    for name in ["config.toml", "config"] {
        let file = dir.join(name);
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(table) = toml::from_str::<toml::Table>(&text) else {
            return Some(CargoConfigSummary {
                file,
                rustc_wrapper: Some("<invalid TOML>".into()),
                jobs: None,
            });
        };
        let build = table.get("build").and_then(|b| b.as_table());
        let rustc_wrapper = build
            .and_then(|b| b.get("rustc-wrapper"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let jobs = build.and_then(|b| b.get("jobs")).map(ToString::to_string);
        return Some(CargoConfigSummary {
            file,
            rustc_wrapper,
            jobs,
        });
    }
    None
}

fn project_jobs_in_ancestors(cwd: &Path, cargo_home: Option<&Path>) -> Option<(String, PathBuf)> {
    let mut dirs: Vec<PathBuf> = cwd.ancestors().map(|d| d.join(".cargo")).collect();
    dirs.extend(cargo_home.map(Path::to_path_buf));
    for d in dirs {
        if let Some(s) = read_cargo_config_summary(&d)
            && let Some(jobs) = s.jobs
        {
            return Some((jobs, s.file));
        }
    }
    None
}

/// Read only `farm/ca.crt` (public CA cert DER, never `ca.key`) to compute the short farm id.
fn short_farm_id_from_disk(data_dir: &Path) -> Option<String> {
    let der = std::fs::read(data_dir.join("farm").join("ca.crt")).ok()?;
    let fp = farm::cert_fingerprint(&der);
    Some(fp.iter().map(|b| format!("{b:02x}")).collect())
}

/// Read up to the last `max_lines` lines from `path`, bounded by `max_bytes` from EOF.
pub fn tail_log(path: &Path, max_lines: usize, max_bytes: usize) -> LogTail {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return LogTail {
            path: path.to_path_buf(),
            exists: false,
            ..LogTail::default()
        };
    };
    let total_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    if max_lines == 0 || total_bytes == 0 {
        return LogTail {
            path: path.to_path_buf(),
            exists: true,
            total_bytes,
            lines: Vec::new(),
            truncated_by_bytes: false,
        };
    }
    let cap = max_bytes.max(1) as u64;
    let (to_read, truncated_by_bytes) = if total_bytes > cap {
        let _ = file.seek(SeekFrom::End(-(cap as i64)));
        (cap as usize, true)
    } else {
        (total_bytes as usize, false)
    };
    let mut buf = Vec::with_capacity(to_read);
    let _ = file.take(to_read as u64).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let mut iter = text.lines();
    if truncated_by_bytes && buf.contains(&b'\n') {
        // Drop the leading partial line after seeking into the middle of the file,
        // unless the entire capped tail has no newline at all (single very long line).
        let _ = iter.next();
    }
    let all: Vec<String> = iter.map(sanitize_dump_line).collect();
    let skip = all.len().saturating_sub(max_lines);
    LogTail {
        path: path.to_path_buf(),
        exists: true,
        total_bytes,
        lines: all.into_iter().skip(skip).collect(),
        truncated_by_bytes,
    }
}

pub(super) fn sanitize_dump_line(line: &str) -> String {
    line.chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect()
}

/// Strictly read-only diagnostic collector. Never reads keys (`ca.key`,
/// `node.key`, `blob.key`, `cache.key`), `ipc.token`, `invites.toml`, or
/// arbitrary environment variables.
pub fn gather_dump(data_dir: &Path, log_lines: usize) -> anyhow::Result<DumpData> {
    let now_unix = crate::node::unix_now();
    let facts = gather(data_dir)?;
    let cwd = std::env::current_dir()?;
    let home = cargo_home();

    let cfg_path = data_dir.join("config.toml");
    let (config_source, config) = match std::fs::read_to_string(&cfg_path) {
        Ok(s) => match toml::from_str::<config::Config>(&s) {
            Ok(c) => ("config.toml".into(), c),
            Err(e) => (
                format!("parse error ({e}); using defaults"),
                config::Config::default(),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            "default (config.toml absent)".into(),
            config::Config::default(),
        ),
        Err(e) => (
            format!("read error ({e}); using defaults"),
            config::Config::default(),
        ),
    };

    let env_vars = DUMP_ENV_VARS
        .iter()
        .map(|&name| (name.to_string(), std::env::var(name).ok()))
        .collect();

    let global_cargo_config = home.as_deref().and_then(read_cargo_config_summary);
    let project_cargo_jobs = project_jobs_in_ancestors(&cwd, home.as_deref());

    let node_id_short = std::fs::read_to_string(data_dir.join("node.id"))
        .ok()
        .map(|s| s.trim().chars().take(16).collect::<String>())
        .filter(|s| !s.is_empty());
    let listen_addr = std::fs::read_to_string(data_dir.join("listen.addr"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let ipc_port = std::fs::read_to_string(ipc::port_path(data_dir))
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok());
    let unresponsive_remaining_secs =
        ipc::unresponsive_until(data_dir).and_then(|u| u.checked_sub(now_unix));
    let peers_book = crate::discovery::PeerBook::load(data_dir)
        .map(|b| b.peers)
        .map_err(|e| format!("{e:#}"));
    let depgraph_entries = crate::depgraph::DepGraph::load(&data_dir.join("depgraph.bin")).len();
    let ccache_usage = crate::ccache::disk_usage(data_dir);
    let env_forward = crate::envlearn::summary(data_dir);

    #[derive(serde::Deserialize, Default)]
    struct AutoToolchainsFile {
        #[serde(default)]
        names: Vec<String>,
    }
    let auto_toolchains = std::fs::read_to_string(data_dir.join("auto-toolchains.toml"))
        .ok()
        .and_then(|s| toml::from_str::<AutoToolchainsFile>(&s).ok())
        .map(|f| f.names);

    let log_tail = tail_log(
        &data_dir.join("logs").join("node.log"),
        log_lines,
        MAX_DUMP_LOG_BYTES,
    );

    Ok(DumpData {
        version: env!("CARGO_PKG_VERSION").to_string(),
        proto_version: crate::proto::PROTO_VERSION,
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        now_unix,
        data_dir: data_dir.to_path_buf(),
        crabfarm_home_env: std::env::var("CRABFARM_HOME").ok(),
        cwd,
        facts,
        config_source,
        config,
        env_vars,
        global_cargo_config,
        project_cargo_jobs,
        disk: DiskSummary {
            short_farm_id: short_farm_id_from_disk(data_dir),
            node_id_short,
            listen_addr,
            ipc_port,
            unresponsive_remaining_secs,
            peers_book,
            depgraph_entries,
            ccache_usage,
            env_forward,
            auto_toolchains,
        },
        log_tail,
    })
}
