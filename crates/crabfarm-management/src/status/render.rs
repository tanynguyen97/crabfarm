//! Pure status-watch text and ANSI frame rendering.

use super::{WatchDelta, ago, clean_cell, counter, mib, reach_of, reach_text};
use crate::node::Reach;
use crate::proto::{PeerInfo, Status};
use std::time::Duration;

const SLOT_BAR_WIDTH: usize = 16;
const SLOT_COL_WIDTH: usize = SLOT_BAR_WIDTH + 10;

/// Format an interval compactly (`1s`, `0.5s`, `250ms`).
pub fn format_interval(d: Duration) -> String {
    let ms = d.as_millis();
    if ms.is_multiple_of(1000) {
        format!("{}s", ms / 1000)
    } else if ms >= 1000 && ms.is_multiple_of(100) {
        format!("{}.{}s", ms / 1000, (ms % 1000) / 100)
    } else if ms < 1000 && ms.is_multiple_of(100) {
        format!("0.{}s", ms / 100)
    } else {
        format!("{ms}ms")
    }
}

/// Format elapsed watch duration (`00:05`, `01:23`, `1:02:03`).
pub fn format_elapsed(d: Duration) -> String {
    let total = d.as_secs();
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Format a byte throughput rate cleanly (`512 B/s`, `48.2 KiB/s`, `3.4 MiB/s`).
pub fn format_rate(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 B/s".to_string();
    }
    if bytes_per_sec < 1024.0 {
        format!("{} B/s", bytes_per_sec.round() as u64)
    } else if bytes_per_sec < 1024.0 * 1024.0 {
        format!("{:.1} KiB/s", bytes_per_sec / 1024.0)
    } else {
        format!("{:.1} MiB/s", bytes_per_sec / (1024.0 * 1024.0))
    }
}

/// ASCII utilization bar, e.g. `[####............]`.
/// Any `busy > 0` with `total > 0` shows at least one `#`, and `busy < total`
/// never fills the last cell so "almost full" is distinct from "full".
pub fn slot_bar(busy: u32, total: u32, width: usize) -> String {
    let filled = if total == 0 || busy == 0 || width == 0 {
        0
    } else if busy >= total {
        width
    } else {
        let raw = ((busy as u64 * width as u64) + (total as u64 / 2)) / total as u64;
        (raw as usize).clamp(1, width.saturating_sub(1).max(1))
    };
    let mut out = String::with_capacity(width + 2);
    out.push('[');
    for _ in 0..filled {
        out.push('#');
    }
    for _ in filled..width {
        out.push('.');
    }
    out.push(']');
    out
}

/// Optional ANSI SGR styling; returns plain text when `color == false`.
#[derive(Clone, Copy)]
struct Theme {
    color: bool,
}

impl Theme {
    fn style(self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
    fn bold(self, text: &str) -> String {
        self.style("1", text)
    }
    fn dim(self, text: &str) -> String {
        self.style("2", text)
    }
    fn green(self, text: &str) -> String {
        self.style("32", text)
    }
    fn yellow(self, text: &str) -> String {
        self.style("33", text)
    }
    fn red_bold(self, text: &str) -> String {
        self.style("1;31", text)
    }
    fn cyan(self, text: &str) -> String {
        self.style("36", text)
    }
}

fn delta_suffix(delta: u64, theme: Theme) -> String {
    if delta == 0 {
        String::new()
    } else {
        format!(" {}", theme.green(&format!("(+{delta})")))
    }
}

fn format_bar_cell(busy: u32, total: u32, accepting: bool, theme: Theme) -> String {
    if !accepting && busy == 0 {
        let plain = format!("{:<w$}", "not accepting", w = SLOT_COL_WIDTH);
        return theme.dim(&plain);
    }
    let bar = slot_bar(busy, total, SLOT_BAR_WIDTH);
    let ratio = format!("{busy:>3}/{total:<3}");
    if !theme.color {
        return format!("{bar} {ratio}");
    }
    let bar_colored = if busy == 0 {
        theme.dim(&bar)
    } else if total > 0 && busy >= total {
        theme.yellow(&bar)
    } else {
        theme.green(&bar)
    };
    let ratio_colored = if busy > 0 {
        theme.bold(&ratio)
    } else {
        theme.dim(&ratio)
    };
    format!("{bar_colored} {ratio_colored}")
}

/// Format one live watch frame when the node answered.
#[allow(clippy::too_many_arguments)]
pub fn format_watch_frame(
    local: &Status,
    peers: &[(PeerInfo, Option<Status>)],
    counters: &[(String, u64)],
    now: u64,
    interval: Duration,
    elapsed: Duration,
    delta: &WatchDelta,
    unresponsive: Option<&str>,
    color: bool,
    final_frame: bool,
) -> String {
    let theme = Theme { color };
    let mut out = String::new();

    // Header bar
    let header = if final_frame {
        format!(
            "crabfarm status  |  watch stopped after {}",
            format_elapsed(elapsed)
        )
    } else {
        format!(
            "crabfarm status  |  watch {}  |  elapsed {}  |  Ctrl+C to stop",
            format_interval(interval),
            format_elapsed(elapsed),
        )
    };
    out.push_str(&theme.bold(&header));
    out.push('\n');

    if let Some(note) = unresponsive {
        out.push_str(&theme.red_bold(note.trim_end()));
        out.push('\n');
    }

    // 1-second summary line
    let online_count = peers.iter().filter(|(_, s)| s.is_some()).count();
    let remote_total: u32 = peers
        .iter()
        .filter_map(|(_, s)| s.as_ref())
        .filter(|s| s.accepting)
        .map(|s| s.slots_total)
        .sum();
    let remote_busy: u32 = peers
        .iter()
        .filter_map(|(_, s)| s.as_ref())
        .filter(|s| s.accepting)
        .map(|s| s.slots_busy.min(s.slots_total))
        .sum();
    let remote_free: u32 = peers
        .iter()
        .filter_map(|(_, s)| s.as_ref())
        .filter(|s| s.accepting)
        .map(|s| s.slots_total.saturating_sub(s.slots_busy))
        .sum();
    let running_local = counter(counters, "running_local");
    let running_remote = counter(counters, "running_remote");
    let local_slots = counter(counters, "local_slots") as u32;

    let peers_part = format!("{online_count}/{} peers online", peers.len());
    let peers_styled = if peers.is_empty() || online_count == 0 {
        theme.yellow(&peers_part)
    } else {
        theme.green(&peers_part)
    };
    let active_part = format!("{running_remote} remote, {running_local} local");
    let active_styled = if running_remote > 0 || running_local > 0 {
        theme.cyan(&active_part)
    } else {
        theme.dim(&active_part)
    };
    out.push_str(&format!(
        "farm: {peers_styled}  |  remote slots: {remote_busy}/{remote_total} busy ({remote_free} free)  |  active: {active_styled}\n\n",
    ));

    // Unified nodes & peers table with visual slot bars
    let local_name = clean_cell(&local.node_name);
    let local_host = clean_cell(&local.host_triple);
    let local_build_label = format!("{local_name} (local)");
    let local_serve_label = format!("{local_name} (serve)");
    let clean_peers: Vec<(String, Option<String>)> = peers
        .iter()
        .map(|(p, s)| {
            (
                clean_cell(&p.node_name),
                s.as_ref().map(|st| clean_cell(&st.host_triple)),
            )
        })
        .collect();
    let name_w = clean_peers
        .iter()
        .map(|(n, _)| n.chars().count())
        .chain([
            4,
            local_build_label.chars().count(),
            local_serve_label.chars().count(),
        ])
        .max()
        .unwrap_or(4);
    let host_w = clean_peers
        .iter()
        .filter_map(|(_, h)| h.as_ref().map(|x| x.chars().count()))
        .chain([4, local_host.chars().count()])
        .max()
        .unwrap_or(4);

    let table_hdr = format!(
        "{:<name_w$}  {:<host_w$}  {:<slot_w$}  {:<9}  {}",
        "NODE",
        "HOST",
        "SLOTS",
        "MODE",
        "LAST SEEN",
        slot_w = SLOT_COL_WIDTH,
    );
    out.push_str(&theme.dim(&table_hdr));
    out.push('\n');

    // Local build slots row
    out.push_str(&format!(
        "{:<name_w$}  {:<host_w$}  {}  {:<9}  {}\n",
        local_build_label,
        local_host,
        format_bar_cell(running_local as u32, local_slots, true, theme),
        "local",
        "now",
    ));
    // Local serving slots row
    out.push_str(&format!(
        "{:<name_w$}  {:<host_w$}  {}  {:<9}  {}\n",
        local_serve_label,
        local_host,
        format_bar_cell(local.slots_busy, local.slots_total, local.accepting, theme),
        "serving",
        "now",
    ));

    let mut failing = Vec::new();
    for ((p, s), (peer_name, peer_host)) in peers.iter().zip(&clean_peers) {
        let reach = reach_of(counters, p);
        if s.is_some() && reach == Reach::Failing {
            failing.push(peer_name.as_str());
        }
        match s {
            Some(s) => {
                let reach_raw = format!("{:<9}", reach_text(reach));
                let reach_styled = match reach {
                    Reach::Direct | Reach::DialBack => theme.green(&reach_raw),
                    Reach::Failing => theme.red_bold(&reach_raw),
                    Reach::Untried => theme.dim(&reach_raw),
                };
                out.push_str(&format!(
                    "{:<name_w$}  {:<host_w$}  {}  {}  {}\n",
                    peer_name,
                    peer_host.as_deref().unwrap_or("-"),
                    format_bar_cell(s.slots_busy, s.slots_total, s.accepting, theme),
                    reach_styled,
                    ago(now, p.last_seen),
                ));
            }
            None => {
                let offline_line = format!(
                    "{:<name_w$}  {:<host_w$}  {:<slot_w$}  {:<9}  {}",
                    peer_name,
                    "-",
                    "offline",
                    "-",
                    ago(now, p.last_seen),
                    slot_w = SLOT_COL_WIDTH,
                );
                out.push_str(&theme.dim(&offline_line));
                out.push('\n');
            }
        }
    }
    out.push('\n');

    if !failing.is_empty() {
        let warn = format!(
            "warning: jobs cannot reach {} in either direction (status gets through, job connections do not); \
             check that the machines can open TCP connections to each other's node port (default 47070)",
            failing.join(", "),
        );
        out.push_str(&theme.red_bold(&warn));
        out.push_str("\n\n");
    }

    // Counters with session deltas & live traffic rates
    let local_total: u64 = counters
        .iter()
        .filter(|(k, _)| k.starts_with("local."))
        .map(|(_, v)| *v)
        .sum();
    let remote_ok = counter(counters, "remote_ok");
    let remote_failed =
        counter(counters, "remote_failed") + counter(counters, "remote_exit_nonzero");
    let failed_delta = if delta.remote_failed > 0 {
        format!(
            " {}",
            theme.red_bold(&format!("(+{})", delta.remote_failed))
        )
    } else {
        String::new()
    };
    out.push_str(&format!(
        "jobs: {} remote ok{}, {} remote failed{}, {} local{}, {} running remote\n",
        remote_ok,
        delta_suffix(delta.remote_ok, theme),
        remote_failed,
        failed_delta,
        local_total,
        delta_suffix(delta.local_total, theme),
        running_remote,
    ));

    let reasons: Vec<String> = counters
        .iter()
        .filter_map(|(k, v)| k.strip_prefix("local.").map(|r| format!("{r} {v}")))
        .collect();
    if !reasons.is_empty() {
        out.push_str(&format!("local because: {}\n", reasons.join(", ")));
    }
    let (unrecorded, changed) = (
        counter(counters, "unknown_dep.not_recorded"),
        counter(counters, "unknown_dep.changed"),
    );
    if unrecorded + changed > 0 {
        out.push_str(&format!(
            "  UnknownDependency: {unrecorded} had a dependency cargo built without crabfarm, {changed} one that changed since; \
             run `crabfarm doctor` in the project\n"
        ));
    }
    let early = counter(counters, "early_notices");
    out.push_str(&format!(
        "pipelining: {} artifact notices relayed before their job ended{}\n",
        early,
        delta_suffix(delta.early_notices, theme),
    ));

    if let Some(line) = super::proc_macro_policy_line(counters) {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(&super::input_reuse_line(counters));
    if delta.input_bytes_reused > 0 || delta.input_jobs_reused > 0 {
        out.push_str(&format!(
            "  input reuse since watch started: +{}, +{} attempts\n",
            mib(delta.input_bytes_reused),
            delta.input_jobs_reused
        ));
    }
    if counter(counters, "cache_enabled") == 0 {
        out.push_str("compile cache: off\n");
    } else {
        let cl = counter(counters, "cache_hit_local");
        let cf = counter(counters, "cache_hit_farm");
        let saved_delta = if delta.cache_bytes_saved > 0 {
            format!(
                " {}",
                theme.green(&format!("(+{})", mib(delta.cache_bytes_saved)))
            )
        } else {
            String::new()
        };
        out.push_str(&format!(
            "compile cache: {} hits{} ({} local, {} farm), {} misses{}, {} reused{}, {} stored, {} served, {} unusable, {} local not cached\n",
            cl + cf,
            delta_suffix(delta.cache_hits, theme),
            cl,
            cf,
            counter(counters, "cache_miss"),
            delta_suffix(delta.cache_miss, theme),
            mib(counter(counters, "cache_bytes_saved")),
            saved_delta,
            counter(counters, "cache_stored"),
            counter(counters, "cache_served"),
            counter(counters, "cache_corrupt") + counter(counters, "cache_error"),
            counter(counters, "cache_local_skipped"),
        ));
    }

    let up_rate = if delta.up_bps >= 1.0 {
        format!(" ({})", theme.cyan(&format_rate(delta.up_bps)))
    } else {
        String::new()
    };
    let down_rate = if delta.down_bps >= 1.0 {
        format!(" ({})", theme.cyan(&format_rate(delta.down_bps)))
    } else {
        String::new()
    };
    out.push_str(&format!(
        "traffic: {} up{}, {} down{}, {} jobs served for peers{}\n",
        mib(counter(counters, "bytes_up")),
        up_rate,
        mib(counter(counters, "bytes_down")),
        down_rate,
        counter(counters, "served"),
        delta_suffix(delta.served, theme),
    ));

    if delta.node_restarted {
        out.push_str(&theme.dim("(node restarted during watch; session deltas reset)\n"));
    }

    out
}

/// Format one watch frame when the local node is offline / not answering.
pub fn format_watch_offline(
    interval: Duration,
    elapsed: Duration,
    unresponsive: Option<&str>,
    color: bool,
    final_frame: bool,
) -> String {
    let theme = Theme { color };
    let mut out = String::new();
    let header = if final_frame {
        format!(
            "crabfarm status  |  watch stopped after {}",
            format_elapsed(elapsed)
        )
    } else {
        format!(
            "crabfarm status  |  watch {}  |  elapsed {}  |  Ctrl+C to stop",
            format_interval(interval),
            format_elapsed(elapsed),
        )
    };
    out.push_str(&theme.bold(&header));
    out.push('\n');
    if let Some(note) = unresponsive {
        out.push_str(&theme.red_bold(note.trim_end()));
        out.push('\n');
    }
    let msg = "node: not running (waiting for node to start; run `crabfarm node` or `crabfarm service install`)";
    out.push_str(&theme.yellow(msg));
    out.push('\n');
    out
}

/// Wrap `body` in flicker-free cursor-home + erase-to-EOL + erase-to-EOS ANSI sequences.
pub fn render_ansi_frame(body: &str) -> String {
    let mut out = String::with_capacity(body.len() + 128);
    out.push_str("\x1b[H");
    for line in body.lines() {
        out.push_str(line);
        out.push_str("\x1b[K\n");
    }
    out.push_str("\x1b[J");
    out
}
