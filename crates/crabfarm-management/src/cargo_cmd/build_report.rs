//! Default aggregate timing for the interval of a Cargo invocation.

use crate::proto::Message;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

pub(super) fn enabled(args: &[String], override_value: Option<&std::ffi::OsStr>) -> bool {
    override_value != Some(std::ffi::OsStr::new("0"))
        && super::subcommand_index(args)
            .is_some_and(|i| super::JOBS_COMMANDS.contains(&args[i].as_str()))
        && !args
            .iter()
            .take_while(|a| a.as_str() != "--")
            .any(|a| matches!(a.as_str(), "--help" | "-h" | "--version" | "-V"))
}

pub(super) fn format(
    elapsed: Duration,
    before: Option<&Message>,
    after: Option<&Message>,
) -> String {
    let mut text = format!(
        "crabfarm build report: Cargo wall time {:.3} s\n",
        elapsed.as_secs_f64()
    );
    let Some(Message::FarmStatus {
        counters: before, ..
    }) = before
    else {
        text.push_str("  node timings unavailable\n");
        return text;
    };
    let Some(Message::FarmStatus {
        counters: after, ..
    }) = after
    else {
        text.push_str("  node timings unavailable after build\n");
        return text;
    };
    let before: BTreeMap<_, _> = before.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let after: BTreeMap<_, _> = after.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    if !before.contains_key("timing.instance") {
        text.push_str("  node does not report build-stage timings\n");
        return text;
    }
    if before.get("timing.instance") != after.get("timing.instance") {
        text.push_str("  node changed during build; stage totals unavailable\n");
        return text;
    }
    let delta = |key: &str| {
        after
            .get(key)
            .copied()
            .unwrap_or_default()
            .saturating_sub(before.get(key).copied().unwrap_or_default())
    };
    let _ = writeln!(
        text,
        "  node activity during build: {} accepted remote, {} unused remote, {} cache hits ({} local, {} farm), {} local compiler returns, {} local retry returns",
        delta("timing.accepted.jobs"),
        delta("timing.unused.jobs"),
        delta("cache_hit_local") + delta("cache_hit_farm"),
        delta("cache_hit_local"),
        delta("cache_hit_farm"),
        delta("timing.local_compiler.samples"),
        delta("timing.local_retry.samples"),
    );
    let attempted_inputs = delta("input_jobs_started");
    if attempted_inputs != 0 {
        let _ = writeln!(
            text,
            "  input reuse: {} bytes across {} of {attempted_inputs} remote jobs that started the compiler (uncompressed)",
            delta("input_bytes_reused"),
            delta("input_jobs_reused"),
        );
    }
    let mut stages = Vec::new();
    let mut add = |key: &str, label: String| {
        let samples = delta(&format!("timing.{key}.samples"));
        if samples != 0 {
            stages.push((delta(&format!("timing.{key}.ms")), label, samples));
        }
    };
    for (key, label) in [
        ("prepare", "input preparation"),
        ("cache_lookup", "cache lookup"),
        ("cache_replay", "cache replay"),
        ("local_queue", "local admission wait"),
        ("local_compiler", "local compiler"),
        ("local_retry", "local retry"),
    ] {
        add(key, label.into());
    }
    for (prefix, label) in [("accepted", "accepted remote"), ("unused", "unused remote")] {
        for (key, stage) in [
            ("connect", "connection"),
            ("reserve", "reservation wait"),
            ("upload", "upload"),
            ("sandbox", "sandbox preparation"),
            ("compiler", "compiler"),
            ("output", "output transfer"),
        ] {
            add(&format!("{prefix}.{key}"), format!("{label}: {stage}"));
        }
    }
    stages.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    if stages.is_empty() {
        text.push_str("  no timed stages observed\n");
    }
    for (ms, label, samples) in stages {
        let _ = writeln!(text, "  {label}: {ms} ms ({samples} samples)");
    }
    let mut reasons = after
        .keys()
        .filter_map(|key| {
            let reason = key.strip_prefix("local.")?;
            let n = delta(key);
            (n > 0).then_some((n, reason))
        })
        .collect::<Vec<_>>();
    reasons.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    if !reasons.is_empty() {
        let reasons = reasons
            .iter()
            .map(|(n, name)| format!("{name} {n}"))
            .collect::<Vec<_>>();
        let _ = writeln!(text, "  local decisions: {}", reasons.join(", "));
    }
    text.push_str("  Node totals include concurrent work, omit compiler calls that bypass the node, and can overlap; stage totals are not wall time.\n");
    text
}
