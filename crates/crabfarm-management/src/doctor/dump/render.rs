//! Pure formatting of a collected diagnostic dump.

use super::super::{Level, counter, diagnose, render};
use super::collect::sanitize_dump_line;
use super::{DumpData, MAX_DUMP_ENV_FORWARD_CRATES};
use crate::config;
use crate::node::Reach;

fn format_toolchain(tc: &crate::proto::ToolchainId, targets: Option<&[String]>) -> String {
    let short_hash: String = tc.commit_hash.chars().take(10).collect();
    let t_list = targets
        .map(|ts| ts.join(", "))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "none".into());
    format!(
        "{} (commit={}, date={}, host={}) targets=[{}]",
        tc.release, short_hash, tc.commit_date, tc.host, t_list
    )
}

pub(super) fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Render [`DumpData`] into a self-contained, secret-free plain-text report.
pub fn render_dump(d: &DumpData) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();

    let _ = writeln!(
        out,
        "=== crabfarm diagnostic dump ({}, proto {}) ===",
        d.version, d.proto_version
    );
    let _ = writeln!(out, "platform: {}/{}", d.os, d.arch);
    let _ = writeln!(out, "unix_time: {}", d.now_unix);
    let _ = writeln!(out, "exe: {}", d.facts.exe.display());
    let _ = writeln!(
        out,
        "on_path: {}",
        d.facts
            .on_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found".into())
    );
    let _ = writeln!(
        out,
        "data_dir: {} (CRABFARM_HOME={})",
        d.data_dir.display(),
        d.crabfarm_home_env.as_deref().unwrap_or("unset")
    );
    let _ = writeln!(out, "cwd: {}", d.cwd.display());
    if let Some(a) = &d.facts.autostart {
        let _ = writeln!(
            out,
            "autostart: {} (stale={}, node_running={})",
            if a.autostart { "on" } else { "off" },
            a.stale,
            a.node_running
        );
    } else {
        let _ = writeln!(out, "autostart: n/a");
    }

    // 1. Doctor findings
    let findings = diagnose(&d.facts);
    let problems = findings
        .iter()
        .filter(|x| x.level == Level::Problem)
        .count();
    let warnings = findings.iter().filter(|x| x.level == Level::Warn).count();
    let _ = writeln!(
        out,
        "\n--- doctor findings ({problems} problem(s), {warnings} warning(s)) ---"
    );
    out.push_str(&render(&findings));

    // 2. Configuration
    let c = &d.config;
    let _ = writeln!(out, "\n--- config ({}) ---", d.config_source);
    let _ = writeln!(
        out,
        "cache_worktrees = {} (stable compiler paths for eligible registry libraries)",
        c.cache_worktrees
    );
    let _ = writeln!(out, "node_name = {:?}", c.node_name);
    let _ = writeln!(out, "listen = {:?}", c.listen);
    let _ = writeln!(
        out,
        "slots = {}  local_slots = {}  accept_remote_jobs = {}  prefer_remote = {}",
        c.slots, c.local_slots, c.accept_remote_jobs, c.prefer_remote
    );
    let _ = writeln!(out, "effective build_mode = {:?}", c.build_mode());
    let _ = writeln!(
        out,
        "proc_macro_policy = {:?} (strict keeps proc-macro consumers local and bypasses result reuse; live-editable in UI Settings > Builds)",
        c.proc_macro_policy
    );
    let _ = writeln!(
        out,
        "remote_incremental = {:?}  auto_install = {} (max={})  mdns = {}",
        c.remote_incremental, c.auto_install, c.max_auto_toolchains, c.mdns
    );
    let _ = writeln!(
        out,
        "cache = {} (entries_max={} GB, blobs_max={} GB, retain_blobs={})  job_timeout_min = {}  accept_build_env = {}",
        c.cache,
        c.cache_entries_max_gb,
        c.cache_max_gb,
        c.retain_blobs,
        c.job_timeout_min,
        c.accept_build_env
    );
    let _ = writeln!(out, "peers = {:?}", c.peers);
    let _ = writeln!(out, "local_only = {:?}", c.local_only);
    let _ = writeln!(out, "sensitive = {:?}", c.sensitive);
    let _ = writeln!(
        out,
        "extra_inputs = {} package declarations (file names omitted)",
        c.extra_inputs.len()
    );
    let _ = writeln!(out, "forward_env (names) = {:?}", c.forward_env);
    let _ = writeln!(out, "accept_env (names) = {:?}", c.accept_env);

    // 3. Cargo & wrapper setup
    let _ = writeln!(out, "\n--- cargo & wrapper setup ---");
    for (k, v) in &d.env_vars {
        match v {
            Some(val) => {
                let _ = writeln!(out, "env {k} = {}", sanitize_dump_line(val));
            }
            None => {
                let _ = writeln!(out, "env {k} = <unset>");
            }
        }
    }
    match &d.global_cargo_config {
        Some(g) => {
            let _ = writeln!(
                out,
                "global cargo config ({}): rustc-wrapper={}, jobs={}",
                g.file.display(),
                g.rustc_wrapper.as_deref().unwrap_or("<unset>"),
                g.jobs.as_deref().unwrap_or("<unset>")
            );
        }
        None => {
            let _ = writeln!(out, "global cargo config: none found");
        }
    }
    match &d.facts.project {
        Some(p) => {
            let _ = writeln!(out, "project root: {}", p.root.display());
            match &p.config_wrapper {
                Some((w, file)) => {
                    let _ = writeln!(
                        out,
                        "project effective rustc-wrapper: {w:?} ({})",
                        file.display()
                    );
                }
                None => {
                    let _ = writeln!(out, "project effective rustc-wrapper: <none>");
                }
            }
            if let Some((jobs, file)) = &d.project_cargo_jobs {
                let _ = writeln!(
                    out,
                    "project effective build.jobs: {jobs} ({})",
                    file.display()
                );
            }
            if let Some(l) = &p.libs {
                let _ = writeln!(
                    out,
                    "project libs ({}): total={}, unrecorded={}, changed={}",
                    l.dir.display(),
                    l.total,
                    l.unrecorded,
                    l.changed
                );
            }
        }
        None => {
            let _ = writeln!(
                out,
                "project: cwd is not inside a Rust project (run inside your project dir to inspect its .cargo/config.toml and target/deps)"
            );
        }
    }

    // 4. Live node & farm state
    let _ = writeln!(out, "\n--- live node & farm state ---");
    match &d.facts.node {
        Some(n) => {
            out.push_str(&crate::status::format_status(
                &n.local,
                &n.peers,
                &n.counters,
                d.now_unix,
            ));
            let _ = writeln!(
                out,
                "\nlocal node: id={} name={} host={} accepting={} slots={}/{} speed={}",
                &n.local.node_id.to_hex()[..16],
                n.local.node_name,
                n.local.host_triple,
                n.local.accepting,
                n.local.slots_busy,
                n.local.slots_total,
                n.local.speed
            );
            let _ = writeln!(out, "local toolchains ({}):", n.local.toolchains.len());
            for (i, tc) in n.local.toolchains.iter().enumerate() {
                let targets = n.local.targets.get(i).map(Vec::as_slice);
                let _ = writeln!(out, "  - {}", format_toolchain(tc, targets));
            }
            if n.peers.is_empty() {
                let _ = writeln!(out, "peers: none");
            } else {
                for (p, s) in &n.peers {
                    let reach = Reach::from_code(counter(
                        &n.counters,
                        &format!("reach.{}", p.node_id.to_hex()),
                    ));
                    match s {
                        Some(st) => {
                            let _ = writeln!(
                                out,
                                "peer {} (id={}): ONLINE host={} accepting={} slots={}/{} speed={} reach={:?} addrs={:?}",
                                crate::proto::log_safe(&p.node_name),
                                &p.node_id.to_hex()[..16],
                                crate::proto::log_safe(&st.host_triple),
                                st.accepting,
                                st.slots_busy,
                                st.slots_total,
                                st.speed,
                                reach,
                                p.addrs
                            );
                            let _ = writeln!(out, "  toolchains ({}):", st.toolchains.len());
                            for (i, tc) in st.toolchains.iter().enumerate() {
                                let targets = st.targets.get(i).map(Vec::as_slice);
                                let _ = writeln!(out, "    - {}", format_toolchain(tc, targets));
                            }
                            if !st.accepting {
                                let _ = writeln!(
                                    out,
                                    "  NOTE: peer has accept_remote_jobs = false; no jobs will be sent to it"
                                );
                            } else if !n.local.toolchains.is_empty() {
                                let matched = n
                                    .local
                                    .toolchains
                                    .iter()
                                    .filter(|lt| {
                                        st.toolchains.iter().zip(&st.targets).any(|(pt, pts)| {
                                            pt.same_compiler(lt)
                                                && pts.iter().any(|t| t == &n.local.host_triple)
                                        })
                                    })
                                    .count();
                                if matched == 0 {
                                    let _ = writeln!(
                                        out,
                                        "  NOTE: 0 of {} local toolchain(s) match this peer with target {} (check rustc version/commit or auto_install)",
                                        n.local.toolchains.len(),
                                        n.local.host_triple
                                    );
                                } else {
                                    let _ = writeln!(
                                        out,
                                        "  toolchain match: {matched}/{} local toolchain(s) ready for {}",
                                        n.local.toolchains.len(),
                                        n.local.host_triple
                                    );
                                }
                            }
                        }
                        None => {
                            let _ = writeln!(
                                out,
                                "peer {} (id={}): OFFLINE last_seen={} addrs={:?}",
                                crate::proto::log_safe(&p.node_name),
                                &p.node_id.to_hex()[..16],
                                p.last_seen,
                                p.addrs
                            );
                        }
                    }
                }
            }
            if c.build_mode() == config::BuildMode::Automatic {
                let _ = writeln!(
                    out,
                    "scheduling note: prefer_remote = false (local_slots={}); when local free slots >= peer free slots, ties run locally (LocalSlotFree)",
                    c.local_slots
                );
            }
            if c.build_mode() == config::BuildMode::PreferLocal {
                let _ = writeln!(
                    out,
                    "scheduling note: prefer_local uses free local slots first, then spills to peers (LocalSlotFree)"
                );
            }
            let mut sorted_counters = n.counters.clone();
            if c.build_mode() == config::BuildMode::Adaptive {
                let _ = writeln!(
                    out,
                    "scheduling note: adaptive prefers eligible peers; local compilers wait for CPU < {}%, RAM reserve >= {} MiB and {} MiB per job",
                    c.adaptive_cpu_percent, c.adaptive_memory_reserve_mb, c.adaptive_job_memory_mb
                );
            }
            sorted_counters.sort_by(|a, b| a.0.cmp(&b.0));
            let _ = writeln!(out, "\ncounters ({}):", sorted_counters.len());
            for (k, v) in sorted_counters {
                let _ = writeln!(out, "  {k} = {v}");
            }
        }
        None => {
            let _ = writeln!(
                out,
                "node did not answer QueryStatus (node_running={})",
                d.facts.node_running
            );
        }
    }

    // 5. On-disk state summary (no keys/tokens)
    let _ = writeln!(out, "\n--- on-disk state (no keys or tokens) ---");
    let _ = writeln!(
        out,
        "farm: in_farm={} created_farm={} short_farm_id={} node_id={}",
        d.facts.in_farm,
        d.facts.created_farm,
        d.disk.short_farm_id.as_deref().unwrap_or("<none>"),
        d.disk.node_id_short.as_deref().unwrap_or("<none>")
    );
    let _ = writeln!(
        out,
        "node.lock: {}  listen.addr: {}  ipc.port: {}",
        if d.facts.node_running {
            "held (running)"
        } else {
            "free"
        },
        d.disk.listen_addr.as_deref().unwrap_or("<absent>"),
        d.disk
            .ipc_port
            .map(|p| p.to_string())
            .unwrap_or_else(|| "<absent>".into())
    );
    let _ = writeln!(
        out,
        "node-unresponsive: {}",
        d.disk
            .unresponsive_remaining_secs
            .map(|s| format!("ACTIVE ({s}s left)"))
            .unwrap_or_else(|| "absent".into())
    );
    match &d.disk.peers_book {
        Ok(peers) => {
            let _ = writeln!(out, "peers.toml: {} peer(s)", peers.len());
            for p in peers {
                let _ = writeln!(
                    out,
                    "  - {} (id={}) addrs={:?} last_seen={}",
                    crate::proto::log_safe(&p.node_name),
                    &p.node_id.to_hex()[..16],
                    p.addrs,
                    p.last_seen
                );
            }
        }
        Err(e) => {
            let _ = writeln!(out, "peers.toml: error ({e})");
        }
    }
    let _ = writeln!(
        out,
        "depgraph.bin: {} recorded entries",
        d.disk.depgraph_entries
    );
    let _ = writeln!(
        out,
        "ccache: {} entries, {} blobs, {}",
        d.disk.ccache_usage.entries,
        d.disk.ccache_usage.blobs,
        format_bytes(d.disk.ccache_usage.bytes)
    );
    let _ = writeln!(
        out,
        "env_forward.toml: {} crate(s) with recorded local env deps (names only)",
        d.disk.env_forward.len()
    );
    for (krate, vars) in d.disk.env_forward.iter().take(MAX_DUMP_ENV_FORWARD_CRATES) {
        let _ = writeln!(out, "  - {krate}: {:?}", vars);
    }
    if d.disk.env_forward.len() > MAX_DUMP_ENV_FORWARD_CRATES {
        let _ = writeln!(
            out,
            "  ... ({} more crates omitted)",
            d.disk.env_forward.len() - MAX_DUMP_ENV_FORWARD_CRATES
        );
    }
    if let Some(auto) = &d.disk.auto_toolchains {
        let _ = writeln!(out, "auto-toolchains.toml: {:?}", auto);
    }

    // 6. Recent node.log tail
    if !d.log_tail.exists {
        let _ = writeln!(
            out,
            "\n--- node.log ({}) ---\n<file does not exist>",
            d.log_tail.path.display()
        );
    } else {
        let _ = writeln!(
            out,
            "\n--- node.log ({}, {}, showing last {} line(s){}) ---",
            d.log_tail.path.display(),
            format_bytes(d.log_tail.total_bytes),
            d.log_tail.lines.len(),
            if d.log_tail.truncated_by_bytes {
                ", tail capped at 256 KiB"
            } else {
                ""
            }
        );
        for line in &d.log_tail.lines {
            out.push_str(line);
            out.push('\n');
        }
    }

    out
}
