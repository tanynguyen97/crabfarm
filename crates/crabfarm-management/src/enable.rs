//! `crabfarm enable` / `disable`: make plain `cargo build` use the farm by
//! writing `build.rustc-wrapper` (and `build.jobs`) into a cargo config file.
//!
//! The file is edited with `toml_edit`, so comments and layout survive. A
//! wrapper that was configured before (sccache) is kept as the inner wrapper
//! in `[env] CRABFARM_INNER_WRAPPER`: cargo applies `[env]` to the wrapper
//! process too (verified with cargo 1.99.1, CF-22), and the wrapper already
//! chains that variable for its local runs (CF-19). `disable` puts the
//! original value back exactly.

use crate::cargo_cmd::{INNER_WRAPPER_ENV, MAX_JOBS, is_crabfarm};
use anyhow::bail;
use document::{INHERITED_MARKER, JobsMark};
use std::path::{Path, PathBuf};
use toml_edit::{Item, Value};

mod document;
mod project;
use document::{
    env_inner, env_item_for, jobs_marker, mark_suffix, move_trailing_before, read_doc,
    remove_table_keep_comments, set_keep_decor, str_of, table_mut, user_comment, write_if_changed,
};
pub use project::{
    GitState, config_file_in, find_project_root, find_project_root_fallback, git_state,
    target_config,
};

/// Trailing comment on the `jobs` line that crabfarm wrote.
const JOBS_MARKER: &str = " # crabfarm enable";

/// Jobs when the user gave none: local slots plus the free remote slots of
/// the running node, else twice the local slots; capped.
pub fn default_jobs(
    local_slots: u32,
    peers: Option<&[(crate::proto::PeerInfo, Option<crate::proto::Status>)]>,
) -> u32 {
    match peers {
        Some(p) => crate::cargo_cmd::farm_jobs(local_slots, p),
        None => local_slots.saturating_mul(2).clamp(1, MAX_JOBS),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct EnableReport {
    pub file: PathBuf,
    /// The `jobs` now in the file, and whether crabfarm set it (false: the
    /// user's own value was kept).
    pub jobs: Option<(i64, bool)>,
    /// The wrapper that was moved to the inner position.
    pub inner: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DisableReport {
    pub file: PathBuf,
    /// crabfarm was the wrapper and is gone now.
    pub was_enabled: bool,
    /// The wrapper that took crabfarm's place again.
    pub restored: Option<String>,
}

/// `RUSTC_WRAPPER` / `CARGO_BUILD_RUSTC_WRAPPER` when set in the environment:
/// cargo lets them override `build.rustc-wrapper` from any config file, so
/// `enable` cannot take effect while one is set (a file cannot fix that).
/// Returns the variable's name (never its value).
pub fn env_wrapper_override(
    env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<&'static str> {
    ["RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"]
        .into_iter()
        .find(|n| env(n).is_some())
}

/// Write the wrapper (and `jobs`) into `file`. `jobs`: `Some(n)` was asked
/// for explicitly and replaces the file's value (remembering it); `None`
/// keeps a value that is already there, else writes `default_jobs`.
///
/// `outer_wrapper` is the wrapper cargo would use for this scope WITHOUT the
/// file (from a parent directory or `CARGO_HOME`, found with cargo's own
/// precedence, never crabfarm). It is chained as the inner wrapper, because a
/// `build.rustc-wrapper` in `file` would otherwise replace it silently.
pub fn enable_file(
    file: &Path,
    exe: &Path,
    explicit_jobs: Option<u32>,
    default_jobs: u32,
    outer_wrapper: Option<&str>,
) -> anyhow::Result<EnableReport> {
    anyhow::ensure!(
        exe.is_absolute(),
        "the crabfarm executable path must be absolute"
    );
    let exe_str = exe.to_string_lossy().into_owned();
    let mut doc = read_doc(file)?;
    let mut inner = None;
    let had_build = doc.contains_key("build");
    let had_env = doc.contains_key("env");

    let existing = {
        let build = table_mut(&mut doc, "build", file)?;
        build.get("rustc-wrapper").map(|i| match str_of(i) {
            Some(s) => Ok(s.to_string()),
            None => Err(anyhow::anyhow!(
                "build.rustc-wrapper in {} is not a string; not touching it",
                file.display()
            )),
        })
    }
    .transpose()?;

    let outer = outer_wrapper.filter(|w| !w.is_empty() && !is_crabfarm(w, Some(exe)));
    match existing {
        // Already crabfarm (maybe another install dir): refresh the path only.
        Some(w) if is_crabfarm(&w, Some(exe)) => {}
        Some(other) => {
            let env = table_mut(&mut doc, "env", file)?;
            if env.contains_key(INNER_WRAPPER_ENV) {
                bail!(
                    "{} already has [env] {INNER_WRAPPER_ENV} next to a different build.rustc-wrapper; \
                     resolve that by hand first",
                    file.display()
                );
            }
            // An empty value switches a wrapper from further out off. It is
            // remembered (and restored) but is never a program to chain to.
            env.insert(INNER_WRAPPER_ENV, env_item_for(&other));
            if !other.is_empty() {
                inner = Some(other);
            }
        }
        None => {
            if let Some(o) = outer {
                let env = table_mut(&mut doc, "env", file)?;
                // A value the user put there already is theirs.
                if !env.contains_key(INNER_WRAPPER_ENV) {
                    let mut v = Value::from(o);
                    v.decor_mut().set_suffix(INHERITED_MARKER);
                    env.insert(INNER_WRAPPER_ENV, Item::Value(v));
                    inner = Some(o.to_string());
                }
            }
        }
    }
    {
        let build = table_mut(&mut doc, "build", file)?;
        set_keep_decor(build, "rustc-wrapper", Value::from(exe_str));
    }

    let jobs = {
        let build = table_mut(&mut doc, "build", file)?;
        let current = build.get("jobs").cloned();
        let current_int = current.as_ref().and_then(|i| i.as_integer());
        let ours = current.as_ref().and_then(jobs_marker);
        match (explicit_jobs, current_int) {
            (Some(n), cur) => {
                // Remember what the user had (value and comment); keep an
                // older memory on re-runs.
                let mark = match (&ours, &current) {
                    (Some(prev), _) => prev.clone(),
                    (None, c) => JobsMark {
                        was: cur,
                        comment: c.as_ref().and_then(user_comment),
                    },
                };
                let mut v = Value::from(i64::from(n));
                v.decor_mut().set_suffix(mark_suffix(&mark));
                build.insert("jobs", Item::Value(v));
                Some((i64::from(n), true))
            }
            (None, Some(cur)) => Some((cur, ours.is_some())),
            (None, None) => {
                let mut v = Value::from(i64::from(default_jobs));
                v.decor_mut().set_suffix(JOBS_MARKER);
                build.insert("jobs", Item::Value(v));
                Some((i64::from(default_jobs), true))
            }
        }
    };

    // `build` is always made first, so it comes first when both are new.
    let first_new = [("build", had_build), ("env", had_env)]
        .into_iter()
        .find(|(name, had)| !had && doc.contains_key(name))
        .map(|(name, _)| name);
    if let Some(name) = first_new {
        move_trailing_before(&mut doc, name);
    }
    write_if_changed(file, &doc)?;
    Ok(EnableReport {
        file: file.to_path_buf(),
        jobs,
        inner,
    })
}

/// Undo `enable_file`: give the earlier wrapper and `jobs` back, or remove
/// what crabfarm added. A file crabfarm is not in is left alone.
pub fn disable_file(file: &Path) -> anyhow::Result<DisableReport> {
    disable_file_if(file, None)
}

/// True when the configured wrapper is exactly `exe` (the same file, or the
/// same path ignoring case and slash direction on Windows).
fn wrapper_is_exe(wrapper: &str, exe: &Path) -> bool {
    if let (Ok(a), Ok(b)) = (std::fs::canonicalize(wrapper), std::fs::canonicalize(exe)) {
        return a == b;
    }
    let norm = |p: &str| {
        let p = p.replace('\\', "/");
        if cfg!(windows) {
            p.to_ascii_lowercase()
        } else {
            p
        }
    };
    norm(wrapper) == norm(&exe.to_string_lossy())
}

/// Like [`disable_file`]; with `only_exe` the file is changed only when its
/// wrapper IS that executable (the uninstaller must not touch a global entry
/// that belongs to another crabfarm install).
pub fn disable_file_if(file: &Path, only_exe: Option<&Path>) -> anyhow::Result<DisableReport> {
    let mut report = DisableReport {
        file: file.to_path_buf(),
        was_enabled: false,
        restored: None,
    };
    if !file.exists() {
        return Ok(report);
    }
    let mut doc = read_doc(file)?;
    let wrapper_is_ours = doc
        .get("build")
        .and_then(Item::as_table_like)
        .and_then(|b| b.get("rustc-wrapper"))
        .and_then(Item::as_str)
        .is_some_and(|w| match only_exe {
            Some(exe) => wrapper_is_exe(w, exe),
            None => is_crabfarm(w, None),
        });
    if !wrapper_is_ours {
        return Ok(report);
    }
    report.was_enabled = true;

    // The wrapper that was in place before, if enable moved one into [env]
    // (or recorded one it inherited from outside the file).
    let stored = doc
        .get("env")
        .and_then(Item::as_table_like)
        .and_then(env_inner);
    let restore = stored.as_ref().filter(|(_, inh)| !inh).map(|(w, _)| w);
    {
        let build = table_mut(&mut doc, "build", file)?;
        match restore {
            Some(w) => set_keep_decor(build, "rustc-wrapper", Value::from(w.clone())),
            None => {
                build.remove("rustc-wrapper");
            }
        }
        match build.get("jobs").and_then(jobs_marker) {
            Some(JobsMark {
                was: Some(was),
                comment,
            }) => {
                let mut v = Value::from(was);
                // Back to the user's line, with their own comment only.
                v.decor_mut().clear();
                v.decor_mut().set_prefix(" ");
                if let Some(c) = comment {
                    v.decor_mut().set_suffix(format!(" {c}"));
                }
                build.insert("jobs", Item::Value(v));
            }
            Some(JobsMark { was: None, .. }) => {
                build.remove("jobs");
            }
            None => {}
        }
        if build.is_empty() {
            remove_table_keep_comments(&mut doc, "build");
        }
    }
    if stored.is_some()
        && let Some(env) = doc.get_mut("env").and_then(Item::as_table_like_mut)
    {
        env.remove(INNER_WRAPPER_ENV);
        if env.is_empty() {
            remove_table_keep_comments(&mut doc, "env");
        }
    }
    report.restored = restore.filter(|w| !w.is_empty()).cloned();
    write_if_changed(file, &doc)?;
    Ok(report)
}

#[cfg(test)]
use project::git_in;
#[cfg(test)]
mod tests;
