//! Bounded Cargo/Git project discovery and config-file selection.

use anyhow::Context;
use std::path::{Path, PathBuf};

/// Longest time `cargo locate-project` may take before the fallback is used.
const LOCATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Directory of the workspace that contains `start`, as cargo itself sees it
/// (`cargo locate-project --workspace`). `None` when cargo is missing, fails
/// or does not answer within the timeout.
/// Run `cmd` (stdin closed, stderr dropped) and return its exit status and
/// stdout. `None` when it cannot start or does not finish within `timeout`.
/// Only small outputs are expected: stdout is read after the child exits.
fn run_quiet(
    cmd: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Option<(std::process::ExitStatus, String)> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            _ => {
                // Our own child: kill and reap it, nothing else.
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    Some((status, out))
}

fn locate_with_cargo(start: &Path) -> Option<PathBuf> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let (status, out) = run_quiet(
        std::process::Command::new(cargo)
            .args(["locate-project", "--workspace", "--message-format", "plain"])
            .current_dir(start),
        LOCATE_TIMEOUT,
    )?;
    if !status.success() {
        return None;
    }
    let manifest = PathBuf::from(out.trim());
    let dir = manifest.parent()?;
    // Only a manifest at or above `start` is a root for it.
    let dir = dir.to_path_buf();
    (manifest.is_file() && start.ancestors().any(|a| same_dir(a, &dir))).then_some(dir)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn manifest_has_workspace(manifest: &Path) -> bool {
    std::fs::read_to_string(manifest)
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .is_some_and(|t| t.contains_key("workspace"))
}

/// Without cargo: the topmost directory at or above the nearest `Cargo.toml`
/// whose manifest has a `[workspace]`, else that nearest directory.
pub fn find_project_root_fallback(start: &Path) -> Option<PathBuf> {
    let nearest = start.ancestors().find(|d| d.join("Cargo.toml").is_file())?;
    let top_workspace = nearest
        .ancestors()
        .filter(|d| manifest_has_workspace(&d.join("Cargo.toml")))
        .last();
    Some(top_workspace.unwrap_or(nearest).to_path_buf())
}

/// How git sees the config file `enable` would write (CF-32): a tracked file
/// must not get this machine's crabfarm path and job count, since one commit
/// carries them to every other machine and CI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitState {
    /// Committed (or staged): `enable` refuses without `--force`.
    Tracked,
    /// In a work tree, neither tracked nor ignored: shows up in `git status`.
    Untracked,
    /// Ignored by `.gitignore` or `.git/info/exclude`.
    Ignored,
    /// Not inside a git work tree.
    NoRepo,
    /// git is missing, failed or did not answer in time.
    Unknown,
}

const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) fn git_in(dir: &Path) -> std::process::Command {
    let mut c = std::process::Command::new("git");
    c.current_dir(dir);
    // Variables that would point git at another repository (set inside hooks
    // or `git bisect run`).
    for v in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
    ] {
        c.env_remove(v);
    }
    c
}

/// Ask git about `file` (which need not exist yet; its folder may not either).
pub fn git_state(file: &Path) -> GitState {
    let Some(dir) = file.ancestors().skip(1).find(|d| d.is_dir()) else {
        return GitState::Unknown;
    };
    let inside = run_quiet(
        git_in(dir).args(["rev-parse", "--is-inside-work-tree"]),
        GIT_TIMEOUT,
    );
    match inside {
        Some((s, out)) if s.success() && out.trim() == "true" => {}
        Some((s, _)) if !s.success() => return GitState::NoRepo,
        Some(_) => return GitState::NoRepo,
        // git missing: only a `.git` above says there may be a repository.
        None => {
            return if dir.ancestors().any(|d| d.join(".git").exists()) {
                GitState::Unknown
            } else {
                GitState::NoRepo
            };
        }
    }
    let path = file.as_os_str();
    match run_quiet(
        git_in(dir)
            .args(["ls-files", "--error-unmatch", "--"])
            .arg(path),
        GIT_TIMEOUT,
    ) {
        Some((s, _)) if s.success() => return GitState::Tracked,
        Some((s, _)) if s.code() == Some(1) => {}
        _ => return GitState::Unknown,
    }
    match run_quiet(
        git_in(dir).args(["check-ignore", "-q", "--"]).arg(path),
        GIT_TIMEOUT,
    ) {
        Some((s, _)) if s.success() => GitState::Ignored,
        Some((s, _)) if s.code() == Some(1) => GitState::Untracked,
        _ => GitState::Unknown,
    }
}

/// The directory `enable` writes `.cargo/config.toml` in: the WORKSPACE root,
/// because cargo reads config files from the directory it runs in upwards and
/// a member's own `.cargo` is ignored when building from the workspace root.
pub fn find_project_root(start: &Path) -> Option<PathBuf> {
    locate_with_cargo(start).or_else(|| find_project_root_fallback(start))
}

/// `<dir>/config.toml`, or the legacy `<dir>/config` when only that exists.
pub fn config_file_in(cargo_dir: &Path) -> PathBuf {
    let new = cargo_dir.join("config.toml");
    let old = cargo_dir.join("config");
    if !new.exists() && old.is_file() {
        old
    } else {
        new
    }
}

/// The config file `enable`/`disable` act on: the project's `.cargo` or, with
/// `global`, `<cargo_home>/config.toml`.
pub fn target_config(
    global: bool,
    cwd: &Path,
    cargo_home: Option<&Path>,
) -> anyhow::Result<PathBuf> {
    if global {
        let home = cargo_home.context("cannot tell CARGO_HOME; set it and try again")?;
        return Ok(config_file_in(home));
    }
    let root = find_project_root(cwd).with_context(|| {
        format!(
            "{} is not inside a Cargo project (no Cargo.toml here or above); \
             run this in a project, or use --global",
            cwd.display()
        )
    })?;
    Ok(config_file_in(&root.join(".cargo")))
}
