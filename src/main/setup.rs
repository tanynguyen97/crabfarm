//! Explicit service, PATH and Cargo enable/disable command workflows.

use super::cli::{PathCmd, ServiceCmd};
use anyhow::Context;
use crabfarm::cargo_cmd;
use crabfarm::config::{self, Config};
use std::path::Path;

pub(super) fn service_cmd(cmd: ServiceCmd) -> anyhow::Result<i32> {
    use crabfarm::service;
    let target = service::current_target()?;
    let mut host = service::RealHost::new(target.data_dir.clone());
    match cmd {
        ServiceCmd::Install => {
            for l in service::install(&mut host, &target)? {
                println!("{l}");
            }
        }
        ServiceCmd::Uninstall => {
            for l in service::uninstall(&mut host, &target)? {
                println!("{l}");
            }
        }
        ServiceCmd::Status => {
            let st = service::status(&host, &target)?;
            println!(
                "autostart: {}{}",
                if st.autostart { "on" } else { "off" },
                if st.stale {
                    " (points at another crabfarm install; run `crabfarm service install` to fix)"
                } else {
                    ""
                }
            );
            println!(
                "node: {}",
                if st.node_running {
                    "running"
                } else {
                    "not running"
                }
            );
        }
    }
    Ok(0)
}

pub(super) fn path_cmd(cmd: PathCmd) -> anyhow::Result<i32> {
    let exe = std::env::current_exe().context("cannot find my own executable")?;
    let dir = exe.parent().context("crabfarm has no parent directory")?;
    #[cfg(windows)]
    {
        use crabfarm::pathenv::{self, Change};
        let dir = dir.to_string_lossy().into_owned();
        let mut env = pathenv::RegistryEnv;
        match cmd {
            PathCmd::Add => match pathenv::add(&mut env, &dir)? {
                Change::Changed => {
                    println!("Added to your PATH: {dir}\nOpen a new terminal to see it.")
                }
                Change::Reordered => println!(
                    "Moved to the front of your PATH: {dir}\n\
                     An earlier entry held another crabfarm; open a new terminal to use this one."
                ),
                Change::Unchanged => println!("Already on your PATH: {dir}"),
            },
            PathCmd::Remove => match pathenv::remove(&mut env, &dir)? {
                Change::Changed => {
                    println!("Removed from your PATH: {dir}\nOpen a new terminal to see it.")
                }
                Change::Reordered => unreachable!("remove never reorders"),
                Change::Unchanged => println!("Was not on your PATH: {dir}"),
            },
        }
    }
    #[cfg(not(windows))]
    {
        let line = crabfarm::pathenv::shell_line(dir);
        match cmd {
            PathCmd::Add => println!(
                "crabfarm does not edit shell profiles. Add this line to your shell profile (~/.profile, ~/.zshrc or ~/.bashrc):\n  {line}"
            ),
            PathCmd::Remove => println!(
                "crabfarm never edited a shell profile. Remove this line from yours if you added it:\n  {line}"
            ),
        }
    }
    Ok(0)
}

/// With autostart on, a node that started before this machine had a farm has
/// exited; start it now (see `service::start_after_setup`).
pub(super) fn start_node_after_setup() {
    use crabfarm::service;
    // Autostart belongs to the default data directory only: with a custom
    // CRABFARM_HOME (tests, a second node) nothing is read or started, so the
    // real Run key is never touched from there.
    if !service::autostart_covers_data_dir(std::env::var_os("CRABFARM_HOME").as_deref()) {
        return;
    }
    let Ok(target) = service::current_target() else {
        return;
    };
    let mut host = service::RealHost::new(target.data_dir.clone());
    match service::start_after_setup(&mut host, &target) {
        Ok(Some(line)) => println!("{line}"),
        Ok(None) => {}
        Err(e) => eprintln!("crabfarm: could not start the node: {e:#}"),
    }
}

fn cargo_home() -> Option<std::path::PathBuf> {
    std::env::var_os("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".cargo")))
}

pub(super) fn enable_cmd(global: bool, jobs: Option<u32>, force: bool) -> anyhow::Result<i32> {
    use crabfarm::enable::{self, GitState};
    let cwd = std::env::current_dir().context("cannot read the current directory")?;
    let file = enable::target_config(global, &cwd, cargo_home().as_deref())?;
    // CF-32: the project file gets this machine's crabfarm path and job count;
    // in a tracked file one commit carries them to every other machine and CI.
    let git = if global {
        GitState::NoRepo
    } else {
        enable::git_state(&file)
    };
    if git == GitState::Tracked && !force {
        eprintln!(
            "{} is tracked by git. `crabfarm enable` would write this machine's crabfarm path and job count into it, \
             and a commit would carry them to every other machine and CI. Nothing was changed.\n\
             Instead:\n  \
             crabfarm cargo build ...    uses the farm for one command and changes no file (an sccache set as\n                              RUSTC_WRAPPER keeps working for local compiles)\n  \
             crabfarm enable --global    writes your user's cargo config instead of the project's\n  \
             crabfarm enable --force     writes the project file anyway; then do not commit it",
            file.display()
        );
        return Ok(1);
    }
    let exe = std::env::current_exe().context("cannot find my own executable")?;
    let data_dir = config::data_dir()?;
    let cfg = Config::load(&data_dir).unwrap_or_default();
    let status = cargo_cmd::query_status(&data_dir);
    let peers = match &status {
        Some(crabfarm::proto::Message::FarmStatus { peers, .. }) => Some(peers.as_slice()),
        _ => None,
    };
    let default = enable::default_jobs(cfg.local_slots, peers);
    // The wrapper cargo uses today for this scope, found with cargo's own
    // precedence and without the environment (a variable is not something to
    // copy into a file; it is warned about below).
    let outer = if global {
        None
    } else {
        cargo_cmd::find_inner_wrapper(&[], &cwd, cargo_home().as_deref(), &|_| None, Some(&exe))
    };
    let r = enable::enable_file(&file, &exe, jobs, default, outer.as_deref())?;
    if !global && let Some(root) = file.parent().and_then(Path::parent) {
        println!(
            "Project root: {} (the workspace root when this is a workspace member).",
            root.display()
        );
    }
    println!("crabfarm is now the rustc wrapper in {}", r.file.display());
    if let Some(w) = &r.inner {
        println!(
            "Your earlier wrapper `{w}` stays in use for local compiles (kept as [env] {}).",
            cargo_cmd::INNER_WRAPPER_ENV
        );
    }
    match r.jobs {
        Some((n, true)) => println!(
            "build.jobs = {n} ({}). Change it with `crabfarm enable --jobs N` or edit that line.",
            if jobs.is_some() {
                "your choice"
            } else if status.is_some() {
                "your local slots plus the free slots in the farm right now"
            } else {
                "twice your local slots; the node is not running, so the farm size is unknown"
            }
        ),
        Some((n, false)) => println!(
            "build.jobs = {n} is your own value and was left alone; `crabfarm enable --jobs N` replaces it."
        ),
        None => {}
    }
    match git {
        GitState::Tracked => eprintln!(
            "WARNING: {} is tracked by git and now holds this machine's crabfarm path: do not commit it \
             (`crabfarm disable` undoes the change).",
            file.display()
        ),
        GitState::Untracked => eprintln!(
            "NOTE: git does not ignore {}. It holds this machine's crabfarm path, so do not commit it; \
             to keep it out of `git status`, add `/.cargo/config.toml` to .git/info/exclude.",
            file.display()
        ),
        GitState::Unknown => eprintln!(
            "NOTE: could not ask git whether {} is tracked. It holds this machine's crabfarm path, so do not commit it.",
            file.display()
        ),
        GitState::Ignored | GitState::NoRepo => {}
    }
    if let Some(name) = enable::env_wrapper_override(&|n| std::env::var_os(n)) {
        eprintln!(
            "WARNING: {name} is set in your environment. Cargo lets it override the config file, \
             so crabfarm is NOT used by plain `cargo build` while it is set (a file cannot change that). \
             `crabfarm cargo build` works anyway: it keeps that wrapper for local compiles."
        );
    }
    println!(
        "Plain `cargo build` in this scope now goes through the farm. Undo with `crabfarm disable`."
    );
    Ok(0)
}

pub(super) fn disable_cmd(global: bool, this_install_only: bool) -> anyhow::Result<i32> {
    use crabfarm::enable;
    let cwd = std::env::current_dir().context("cannot read the current directory")?;
    let file = enable::target_config(global, &cwd, cargo_home().as_deref())?;
    let exe = std::env::current_exe().context("cannot find my own executable")?;
    let r = enable::disable_file_if(&file, this_install_only.then_some(exe.as_path()))?;
    if !r.was_enabled {
        println!(
            "crabfarm was not enabled in {}; nothing changed.",
            r.file.display()
        );
    } else {
        println!("crabfarm is off in {}.", r.file.display());
        if let Some(w) = r.restored {
            println!("Your earlier wrapper `{w}` is back.");
        }
    }
    Ok(0)
}
