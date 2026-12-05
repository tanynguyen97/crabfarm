//! `crabfarm doctor` (CF-38): look at everything that makes a farm build work
//! on this machine, say what is wrong in one line each with the way out, and
//! with `--fix` repair what is safe to repair here (start the node, point
//! autostart at this install, drop a stale "node did not answer" marker).
//!
//! Facts are gathered first ([`gather`]), the findings come from them alone
//! ([`diagnose`], tested), so the checks never change anything by looking.
//! Nothing here edits PATH, the environment, the firewall or a project file.

use crate::cargo_cmd;
use crate::proto::{PeerInfo, Status};
use crate::{config, ipc, service};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Note,
    Warn,
    Problem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    StartNode,
    RepairAutostart,
    ClearUnresponsive,
}

#[derive(Debug)]
pub struct Finding {
    pub level: Level,
    pub text: String,
    /// What the user does about it (shown under the finding).
    pub hint: Option<String>,
    /// What `--fix` does about it.
    pub fix: Option<Fix>,
}

fn f(level: Level, text: impl Into<String>) -> Finding {
    Finding {
        level,
        text: text.into(),
        hint: None,
        fix: None,
    }
}

impl Finding {
    fn hint(mut self, h: impl Into<String>) -> Finding {
        self.hint = Some(h.into());
        self
    }
    fn fix(mut self, x: Fix) -> Finding {
        self.fix = Some(x);
        self
    }
}

/// Libraries under a project's target directory, against the node's records.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Libs {
    pub dir: PathBuf,
    pub total: usize,
    /// No current crabfarm dependency record.
    pub unrecorded: usize,
    /// Built through crabfarm, changed on disk since.
    pub changed: usize,
}

#[derive(Debug, Default)]
pub struct Project {
    pub root: PathBuf,
    /// The wrapper cargo's config files name (environment left out).
    pub config_wrapper: Option<(String, PathBuf)>,
    pub libs: Option<Libs>,
}

pub struct NodeView {
    pub local: Status,
    pub peers: Vec<(PeerInfo, Option<Status>)>,
    pub counters: Vec<(String, u64)>,
}

#[derive(Default)]
pub struct Facts {
    pub exe: PathBuf,
    pub in_farm: bool,
    pub created_farm: bool,
    pub node_running: bool,
    pub node: Option<NodeView>,
    pub unresponsive: bool,
    /// `None` when autostart does not apply (a custom CRABFARM_HOME) or
    /// cannot be read.
    pub autostart: Option<service::Status>,
    /// The `crabfarm` a terminal finds first on PATH.
    pub on_path: Option<PathBuf>,
    /// `RUSTC_WRAPPER` / `CARGO_BUILD_RUSTC_WRAPPER` set to something that is
    /// not crabfarm: (variable, value).
    pub env_wrappers: Vec<(String, String)>,
    pub project: Option<Project>,
    pub listen_port: Option<u16>,
    /// Path to `<data>/logs/node.log`, shown as a note when problems or
    /// warnings exist (CF-45).
    pub log_path: Option<PathBuf>,
    pub routing: Option<crate::route::Status>,
}

// ------------------------------------------------------------------ command

fn apply(fix: Fix, data_dir: &Path, exe: &Path) -> anyhow::Result<String> {
    use service::Host;
    match fix {
        Fix::StartNode => {
            let daemon = service::daemon_path(exe)?;
            service::RealHost::new(data_dir.to_path_buf()).start_detached(&daemon)?;
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if cargo_cmd::query_status(data_dir).is_some() {
                    return Ok("started the node".into());
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            anyhow::bail!(
                "started crabfarmd, but it does not answer yet; see the log in {}",
                data_dir.join("logs").display()
            )
        }
        Fix::RepairAutostart => {
            let t = service::current_target()?;
            let mut host = service::RealHost::new(t.data_dir.clone());
            Ok(service::install(&mut host, &t)?.join(" "))
        }
        Fix::ClearUnresponsive => {
            ipc::clear_unresponsive(data_dir);
            Ok("wrappers use the node again".into())
        }
    }
}

fn label(l: Level) -> &'static str {
    match l {
        Level::Ok => "ok     ",
        Level::Note => "note   ",
        Level::Warn => "warning",
        Level::Problem => "PROBLEM",
    }
}

pub fn render(findings: &[Finding]) -> String {
    let mut out = String::new();
    for x in findings {
        out.push_str(&format!("{}  {}\n", label(x.level), x.text));
        if let Some(h) = &x.hint {
            out.push_str(&format!("         -> {h}\n"));
        }
    }
    out
}

pub fn run(fix: bool) -> anyhow::Result<i32> {
    let data_dir = config::data_dir()?;
    let facts = gather(&data_dir)?;
    println!(
        "crabfarm doctor {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        facts.exe.display()
    );
    let findings = diagnose(&facts);
    print!("{}", render(&findings));
    let problems = findings
        .iter()
        .filter(|x| x.level == Level::Problem)
        .count();
    let warnings = findings.iter().filter(|x| x.level == Level::Warn).count();
    let fixable: Vec<Fix> = findings.iter().filter_map(|x| x.fix).collect();
    println!(
        "\n{problems} problem(s), {warnings} warning(s).{}",
        if fixable.is_empty() || fix {
            String::new()
        } else {
            format!(
                " `crabfarm doctor --fix` repairs {} of them here.",
                fixable.len()
            )
        }
    );
    if !fix || fixable.is_empty() {
        return Ok(i32::from(problems > 0));
    }
    let mut failed = false;
    for x in fixable {
        match apply(x, &data_dir, &facts.exe) {
            Ok(done) => println!("fixed: {done}"),
            Err(e) => {
                failed = true;
                println!("could not fix: {e:#}");
            }
        }
    }
    println!("Run `crabfarm doctor` again to check.");
    Ok(i32::from(failed))
}

use diagnosis::counter;
use gather::cargo_home;
mod diagnosis;
mod gather;
pub use diagnosis::diagnose;
pub use gather::{gather, gather_for_project, scan_libs};

#[cfg(test)]
use crate::node::Reach;

mod maintenance;
pub use maintenance::{Maintenance, maintain};

mod dump;
pub use dump::{
    CargoConfigSummary, DEFAULT_DUMP_LOG_LINES, DiskSummary, DumpData, LogTail, MAX_DUMP_LOG_BYTES,
    gather_dump, render_dump, run_dump, tail_log,
};

#[cfg(test)]
mod tests;
