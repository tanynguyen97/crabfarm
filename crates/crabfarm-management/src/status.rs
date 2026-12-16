//! `crabfarm status` and `crabfarm status --watch` (DESIGN section 13).

use crate::config;
use crate::node::Reach;
#[cfg(test)]
use crate::proto::Message;
use crate::proto::{PeerInfo, Status};
use std::time::Duration;

/// Default refresh interval for `crabfarm status --watch`.
pub const DEFAULT_WATCH_INTERVAL: Duration = Duration::from_secs(1);
/// Minimum allowed `--interval` (100 ms) so polling never spins the node.
pub const MIN_WATCH_INTERVAL_MS: u64 = 100;
/// Maximum allowed `--interval` (1 hour).
pub const MAX_WATCH_INTERVAL_SECS: u64 = 3600;

/// Strip control characters (including ANSI ESC and newlines) from peer-supplied
/// text before rendering it to a terminal.
fn clean_cell(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

fn counter(counters: &[(String, u64)], name: &str) -> u64 {
    counters
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| *v)
        .unwrap_or(0)
}

fn ago(now: u64, then: u64) -> String {
    let s = now.saturating_sub(then);
    match s {
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        _ => format!("{}h ago", s / 3600),
    }
}

/// How job connections reach `p` (CF-34), from the node's `reach.<id>` counter.
fn reach_of(counters: &[(String, u64)], p: &PeerInfo) -> Reach {
    Reach::from_code(counter(counters, &format!("reach.{}", p.node_id.to_hex())))
}

fn reach_text(r: Reach) -> &'static str {
    match r {
        Reach::Untried => "-",
        Reach::Direct => "direct",
        Reach::DialBack => "dial-back",
        Reach::Failing => "FAILING",
    }
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// The table, first line is the answer to "is my farm usable".
pub fn format_status(
    local: &Status,
    peers: &[(PeerInfo, Option<Status>)],
    counters: &[(String, u64)],
    now: u64,
) -> String {
    let online: Vec<&(PeerInfo, Option<Status>)> =
        peers.iter().filter(|(_, s)| s.is_some()).collect();
    let free: u32 = online
        .iter()
        .filter_map(|(_, s)| s.as_ref())
        .filter(|s| s.accepting)
        .map(|s| s.slots_total.saturating_sub(s.slots_busy))
        .sum();
    let mut out = String::new();
    out.push_str(&format!(
        "farm: {} of {} peers online, {} free remote slots\n",
        online.len(),
        peers.len(),
        free
    ));
    out.push_str(&format!(
        "this node: {} ({}), serving {}/{}, local {}/{} running\n\n",
        local.node_name,
        local.host_triple,
        local.slots_busy,
        local.slots_total,
        counter(counters, "running_local"),
        crabfarm_protocol::status::ReportedSettings::local_slots(counters).unwrap_or(0),
    ));
    if !peers.is_empty() {
        let w = peers
            .iter()
            .map(|(p, _)| p.node_name.chars().count())
            .max()
            .unwrap_or(4)
            .max(4);
        out.push_str(&format!(
            "{:<w$}  {:<28}  {:<7}  {:<9}  {}\n",
            "PEER",
            "HOST",
            "SLOTS",
            "JOBS",
            "LAST SEEN",
            w = w
        ));
        let mut failing = Vec::new();
        for (p, s) in peers {
            let reach = reach_of(counters, p);
            if s.is_some() && reach == Reach::Failing {
                failing.push(p.node_name.as_str());
            }
            match s {
                Some(s) => out.push_str(&format!(
                    "{:<w$}  {:<28}  {:<7}  {:<9}  {}\n",
                    p.node_name,
                    s.host_triple,
                    format!("{}/{}", s.slots_busy, s.slots_total),
                    reach_text(reach),
                    ago(now, p.last_seen),
                    w = w
                )),
                None => out.push_str(&format!(
                    "{:<w$}  {:<28}  {:<7}  {:<9}  {}\n",
                    p.node_name,
                    "-",
                    "offline",
                    "-",
                    ago(now, p.last_seen),
                    w = w
                )),
            }
        }
        out.push('\n');
        if !failing.is_empty() {
            out.push_str(&format!(
                "warning: jobs cannot reach {} in either direction (status gets through, job connections do not); \
                 check that the machines can open TCP connections to each other's node port (default 47070)\n\n",
                failing.join(", "),
            ));
        }
    }
    let local_total: u64 = counters
        .iter()
        .filter(|(k, _)| k.starts_with("local."))
        .map(|(_, v)| *v)
        .sum();
    out.push_str(&format!(
        "jobs: {} remote ok, {} remote failed, {} local, {} running remote\n",
        counter(counters, "remote_ok"),
        counter(counters, "remote_failed") + counter(counters, "remote_exit_nonzero"),
        local_total,
        counter(counters, "running_remote"),
    ));
    out.push_str(&crate::local_guidance::format(counters));
    let (unrecorded, changed) = (
        counter(counters, "unknown_dep.not_recorded"),
        counter(counters, "unknown_dep.changed"),
    );
    if unrecorded + changed > 0 {
        out.push_str(&format!(
            "  UnknownDependency: {unrecorded} had a dependency with no current record, {changed} one that changed since; \
             run `crabfarm doctor` in the project\n"
        ));
    }
    out.push_str(&format!(
        "pipelining: {} artifact notices relayed before their job ended\n",
        counter(counters, "early_notices"),
    ));
    if let Some(line) = proc_macro_policy_line(counters) {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(&input_reuse_line(counters));
    out.push_str(&cache_line(counters));
    out.push_str(&format!(
        "traffic: {} up, {} down, {} jobs served for peers\n",
        mib(counter(counters, "bytes_up")),
        mib(counter(counters, "bytes_down")),
        counter(counters, "served")
    ));
    out
}

/// Explain the strict policy and its coverage cost using node counters.
/// Counts cover submitted jobs since restart, including intentional local work.
pub fn proc_macro_policy_line(counters: &[(String, u64)]) -> Option<String> {
    (crabfarm_protocol::status::ReportedSettings::proc_macro_policy(counters)
        == Some(config::ProcMacroPolicy::Strict)).then(|| {
        format!(
            "proc-macro policy: strict; {} proc-macro dependency jobs kept local since node restart: unverified macro inputs; remote execution and result reuse disabled for these jobs",
            counter(counters, "proc_macro_strict_local")
        )
    })
}

fn input_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1 << 20 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else if bytes < 1 << 30 {
        mib(bytes)
    } else if bytes < 1 << 40 {
        format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.1} TiB", bytes as f64 / (1u64 << 40) as f64)
    }
}

/// Retained inputs reduce uploads; these are uncompressed content bytes.
pub fn input_reuse_line(counters: &[(String, u64)]) -> String {
    if crabfarm_protocol::status::Capabilities::from_counters(counters).input_reuse != Some(true) {
        return "input reuse: unavailable on this node\n".into();
    }
    format!(
        "input reuse: {} ({} blobs) across {} of {} remote compilation attempts since node restart; {} requested (uncompressed)\n",
        input_bytes(counter(counters, "input_bytes_reused")),
        counter(counters, "input_blobs_reused"),
        counter(counters, "input_jobs_reused"),
        counter(counters, "input_jobs_started"),
        input_bytes(counter(counters, "input_bytes_requested"))
    )
}

/// The compile cache line of `crabfarm status` and `crabfarm cache stats`
/// (DESIGN section 16): hits (this node / the farm), misses, output reused.
pub fn cache_line(counters: &[(String, u64)]) -> String {
    if Capabilities::from_counters(counters).cache_available != Some(true) {
        return "compile cache: off
"
        .to_string();
    }
    let local = counter(counters, "cache_hit_local");
    let farm = counter(counters, "cache_hit_farm");
    format!(
        "compile cache: {} hits ({} local, {} farm), {} misses, {} of rustc output reused, {} stored, {} served to peers, {} unusable, {} local results not cached: they may depend on more than the key covers
",
        local + farm,
        local,
        farm,
        counter(counters, "cache_miss"),
        mib(counter(counters, "cache_bytes_saved")),
        counter(counters, "cache_stored"),
        counter(counters, "cache_served"),
        counter(counters, "cache_corrupt") + counter(counters, "cache_error"),
        counter(counters, "cache_local_skipped"),
    )
}

/// `crabfarm cache stats`: what is on disk, and the node's counters when it runs.
pub fn cache_stats() -> i32 {
    let Ok(data_dir) = config::data_dir() else {
        eprintln!("crabfarm: cannot find the data directory");
        return 1;
    };
    let cfg = config::Config::load(&data_dir).unwrap_or_default();
    let u = crate::ccache::disk_usage(&data_dir);
    println!(
        "{} entries, {} files, {} on disk (limit {} GB, unused age {} days; 0 disables age cleanup, config `cache = {}`)",
        u.entries,
        u.blobs,
        mib(u.bytes),
        cfg.cache_entries_max_gb,
        cfg.cache_max_age_days,
        cfg.cache
    );
    match query_status(&data_dir) {
        Some(StatusReply { counters, .. }) => {
            print!("{}{}", input_reuse_line(&counters), cache_line(&counters))
        }
        _ => println!("The node is not running, so there are no hit counters."),
    }
    0
}

/// `crabfarm cache clear`: delete every entry and file.
pub fn cache_clear() -> i32 {
    let Ok(data_dir) = config::data_dir() else {
        eprintln!("crabfarm: cannot find the data directory");
        return 1;
    };
    match crate::ccache::clear(&data_dir) {
        Ok(u) => {
            println!(
                "Removed {} entries ({} files, {}).",
                u.entries,
                u.blobs,
                mib(u.bytes)
            );
            0
        }
        Err(e) => {
            eprintln!("crabfarm: {e:#}");
            1
        }
    }
}

/// The line shown while wrappers skip the node because one of them found it
/// silent (CF-25), `None` when there is no such finding.
pub fn unresponsive_note(until: Option<u64>, now: u64) -> Option<String> {
    let left = until?.checked_sub(now).filter(|s| *s > 0)?;
    Some(format!(
        "warning: the node did not answer a wrapper recently; rustc runs locally without asking it for {left} more seconds (a node that answers removes this)\n"
    ))
}

pub fn run() -> i32 {
    let Ok(data_dir) = config::data_dir() else {
        eprintln!("crabfarm: cannot find the data directory");
        return 1;
    };
    let now = crate::node::unix_now();
    let note = unresponsive_note(crate::ipc::unresponsive_until(&data_dir), now);
    match query_status(&data_dir) {
        Some(StatusReply {
            local,
            peers,
            counters,
        }) => {
            if let Some(n) = &note {
                print!("{n}");
            }
            print!("{}", format_status(&local, &peers, &counters, now));
            0
        }
        _ => {
            if let Some(n) = &note {
                eprint!("{n}");
            }
            eprintln!("crabfarm: the node is not running. Start it with `crabfarm node`.");
            1
        }
    }
}

mod client;
mod render;
mod session;
mod terminal;
mod watch;

pub use client::{
    ActiveSettings, Capabilities, IpcStatusClient, IpcWatchSource, Observation, ReportedSettings,
    StatusReply, WatchSample, WatchSource, counter as counter_value, farm_host, observe,
    observe_with_activity, query_activity, query_status,
};
pub use crabfarm_protocol::status::{ACTIVITY_REVISION, node_version};
pub use render::{
    format_elapsed, format_interval, format_rate, format_watch_frame, format_watch_offline,
    render_ansi_frame, slot_bar,
};
pub use session::{WatchDelta, WatchState};
pub use watch::{parse_watch_interval, run_watch, watch_loop};

#[cfg(test)]
use crate::ipc;
#[cfg(test)]
use std::time::Instant;
#[cfg(test)]
mod tests;
