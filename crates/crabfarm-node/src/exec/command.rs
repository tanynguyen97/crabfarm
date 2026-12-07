//! Peer-local compiler arguments, linker selection and environment filtering.

use crate::paths::{SandboxMap, host_style};
use crate::proto::{Arg, ClientPath, JobSpec};
use crate::rustc_args::render_args;
use crate::toolchain::Installed;
use std::path::Path;

/// Build-related variables the node must not leak into a job: the job gets
/// its own only from the submitter (`spec.env`). System variables (PATH,
/// SystemRoot, LIB, INCLUDE, ...) stay because rustc and the MSVC linker need them.
pub(super) fn is_build_var(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.starts_with("CARGO")
        || n.starts_with("RUSTC")
        || n.starts_with("RUSTDOC")
        || n.starts_with("DEP_")
        || crate::guard::APPLE_DEPLOYMENT_VARS.contains(&n.as_str())
        || matches!(
            n.as_str(),
            "RUSTFLAGS"
                | "OUT_DIR"
                | "TARGET"
                | "HOST"
                | "PROFILE"
                | "NUM_JOBS"
                | "OPT_LEVEL"
                | "DEBUG"
                | "MAKEFLAGS"
                | "MFLAGS"
        )
}

/// Linker programs a job may name by absolute path (the submitter's own
/// toolchain layout); anything else is dropped.
fn known_linker(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "link"
            | "lld-link"
            | "rust-lld"
            | "ld"
            | "ld.lld"
            | "lld"
            | "cc"
            | "gcc"
            | "g++"
            | "c++"
            | "clang"
            | "clang++"
    ) || ["-gcc", "-g++", "-clang", "-cc"]
        .iter()
        .any(|s| stem.ends_with(s))
}

fn under_dir(p: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('\\', "/")
    };
    norm(p).starts_with(&norm(dir))
}

/// The submitter's `-C linker=<absolute path>` names a file of ITS machine.
/// Keep it (as that native path, not a sandbox path) only when this peer has
/// the same host triple and a known linker program at exactly that path,
/// outside the job sandboxes; otherwise drop the flag and let rustc use its
/// default linker (rustc_args docs, DESIGN section 5).
fn linker_on_this_peer(
    spec: &JobSpec,
    toolchain: &Installed,
    jobs_dir: &Path,
    p: &ClientPath,
) -> Option<String> {
    if spec.toolchain.host != toolchain.id.host || p.style != host_style() {
        return None;
    }
    let native = Path::new(&p.path);
    (native.is_file() && known_linker(native) && !under_dir(native, jobs_dir))
        .then(|| p.path.clone())
}

/// `render_args` with the sandbox mapping, except for `-C linker=<path>`.
pub(super) fn render_job_args(
    spec: &JobSpec,
    map: &SandboxMap,
    toolchain: &Installed,
    jobs_dir: &Path,
) -> Vec<String> {
    let args = &spec.args;
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        match (&args[i], args.get(i + 1)) {
            // `-C linker=<path>`: flag and value are separate arguments.
            (Arg::Plain(flag), Some(Arg::PrefixedPath { prefix, path }))
                if (flag == "-C" || flag == "--codegen") && prefix == "linker=" =>
            {
                match linker_on_this_peer(spec, toolchain, jobs_dir, path) {
                    Some(native) => {
                        out.push(flag.clone());
                        out.push(format!("linker={native}"));
                    }
                    None => {
                        tracing::debug!(
                            crate_name = crate::proto::log_safe(&spec.crate_name).as_str(),
                            "dropped -C linker"
                        )
                    }
                }
                i += 2;
            }
            (Arg::PrefixedPath { prefix, path }, _) if prefix.ends_with("linker=") => {
                match linker_on_this_peer(spec, toolchain, jobs_dir, path) {
                    Some(native) => out.push(format!("{prefix}{native}")),
                    None => {
                        tracing::debug!(
                            crate_name = crate::proto::log_safe(&spec.crate_name).as_str(),
                            "dropped -C linker"
                        )
                    }
                }
                i += 1;
            }
            (a, _) => {
                out.extend(render_args(std::slice::from_ref(a), &|p| map.render(p)));
                i += 1;
            }
        }
    }
    out
}

/// Final executable links must never fall back to rustc's default linker.
pub(super) fn checked_link_args(
    spec: &JobSpec,
    map: &SandboxMap,
    toolchain: &Installed,
    jobs_dir: &Path,
) -> anyhow::Result<Vec<String>> {
    if spec.link_profile.is_some() {
        for arg in &spec.args {
            if let Arg::PrefixedPath { prefix, path } = arg
                && prefix.ends_with("linker=")
            {
                anyhow::ensure!(
                    linker_on_this_peer(spec, toolchain, jobs_dir, path).is_some(),
                    "verified linker is unavailable"
                );
            }
        }
    }
    Ok(render_job_args(spec, map, toolchain, jobs_dir))
}

/// A macOS dynamic library records the path it was linked to as its own
/// install name, which would be the sandbox path (CF-29). Nothing resolves a
/// proc-macro through its install name (rustc loads it by path), so the name is
/// set to a neutral `@rpath/<file>`; without it every proc macro built on a Mac
/// peer would be rejected by the sandbox-path scan and rebuilt locally.
pub(super) fn dylib_install_name_args(spec: &JobSpec) -> Vec<String> {
    if !spec.target.contains("apple-darwin") {
        return Vec::new();
    }
    let plain: Vec<&str> = spec
        .args
        .iter()
        .filter_map(|a| match a {
            Arg::Plain(s) => Some(s.as_str()),
            _ => None,
        })
        .collect();
    // The value of `--flag value` / `--flag=value` (and `-C key=value`).
    let value = |flag: &str, key: Option<&str>| -> Option<&str> {
        plain.iter().enumerate().find_map(|(i, s)| {
            if let Some(v) = s.strip_prefix(&format!("{flag}=")) {
                return Some(v);
            }
            if *s == flag {
                let next = *plain.get(i + 1)?;
                return match key {
                    Some(k) => next.strip_prefix(&format!("{k}=")),
                    None => Some(next),
                };
            }
            None
        })
    };
    let crate_type = value("--crate-type", None);
    // The guard only lets `lib`, `rlib` and `proc-macro` through, so this only
    // ever fires for proc-macros.
    if crate_type != Some("proc-macro") {
        return Vec::new();
    }
    let name = value("--crate-name", None).unwrap_or(&spec.crate_name);
    let extra = plain
        .iter()
        .find_map(|s| s.strip_prefix("extra-filename="))
        .unwrap_or("");
    // Both parts are spliced into one `-Wl,` argument, where a comma would start
    // another linker argument: allow only the characters cargo itself uses
    // (crate names and `-<hash>` suffixes) and otherwise add nothing (the
    // install name is then the sandbox path, which the output scan catches).
    let safe = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    if name.is_empty() || !safe(name) || !safe(extra) {
        return Vec::new();
    }
    vec![
        "-C".into(),
        format!("link-arg=-Wl,-install_name,@rpath/lib{name}{extra}.dylib"),
    ]
}
