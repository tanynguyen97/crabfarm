//! `crabfarm cargo <args>`: cargo with crabfarm as `RUSTC_WRAPPER` and a
//! farm-sized `-j` (DESIGN sections 2 and 4).

use crate::config::{self, Config};
#[cfg(test)]
use crate::ipc;
use crate::proto::Message;
use crabfarm_platform::repository::{REPO_NAME_ENV, repo_name_for};
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

mod build_report;
mod report_history;

/// Environment variable through which `crabfarm cargo` hands the wrapper that
/// was configured before it (sccache, say) to the wrapper process: local rustc
/// runs go through it, remote runs are unaffected (CF-19).
pub const INNER_WRAPPER_ENV: &str = "CRABFARM_INNER_WRAPPER";

/// `-j` cap (DESIGN section 4).
pub use crate::proto::MAX_JOBS;

/// Subcommands that accept `-j`; anything else gets no extra flag.
const JOBS_COMMANDS: [&str; 19] = [
    "build", "b", "check", "c", "clippy", "test", "t", "run", "r", "bench", "doc", "d", "install",
    "rustc", "rustdoc", "fix", "package", "publish", "miri",
];

/// Global options that take their value as the next argument.
const GLOBAL_WITH_VALUE: [&str; 4] = ["--config", "-Z", "-C", "--color"];

/// Index of the cargo subcommand (`+toolchain` and global options skipped).
pub fn subcommand_index(args: &[String]) -> Option<usize> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a.starts_with('+') {
            i += 1;
        } else if a.starts_with('-') {
            i += if GLOBAL_WITH_VALUE.contains(&a) { 2 } else { 1 };
        } else {
            return Some(i);
        }
    }
    None
}

/// True when the user already chose a job count (before any `--`).
pub fn has_jobs_flag(args: &[String]) -> bool {
    for a in args {
        if a == "--" {
            return false;
        }
        if a == "-j" || a == "--jobs" || a.starts_with("--jobs=") || a.starts_with("-j=") {
            return true;
        }
        if let Some(rest) = a.strip_prefix("-j")
            && rest.starts_with(|c: char| c.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

/// True when `build.jobs` is set in any `--config` argument.
fn jobs_in_args(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        let value = if a == "--config" {
            i += 1;
            args.get(i).map(String::as_str)
        } else {
            a.strip_prefix("--config=")
        };
        if let Some(kv) = value
            && kv
                .split_once('=')
                .is_some_and(|(k, _)| k.trim() == "build.jobs")
        {
            return true;
        }
        i += 1;
    }
    false
}

/// True when some `.cargo/config.toml` from `cwd` up, or `<CARGO_HOME>/config.toml`,
/// sets `build.jobs`.
fn jobs_in_config_files(cwd: &Path, cargo_home: Option<&Path>) -> bool {
    let mut dirs: Vec<PathBuf> = cwd.ancestors().map(|d| d.join(".cargo")).collect();
    dirs.extend(cargo_home.map(Path::to_path_buf));
    dirs.iter().any(|d| {
        ["config.toml", "config"].iter().any(|f| {
            std::fs::read_to_string(d.join(f))
                .ok()
                .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
                .and_then(|t| t.get("build")?.as_table()?.get("jobs").cloned())
                .is_some()
        })
    })
}

/// True when the user already chose a job count in any way cargo knows: `-j`,
/// `--jobs`, `-j=N`, `--config build.jobs=`, `CARGO_BUILD_JOBS`, or `build.jobs`
/// in a config file (CF-19). Then crabfarm adds nothing.
pub fn user_set_jobs(
    args: &[String],
    cwd: &Path,
    cargo_home: Option<&Path>,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> bool {
    has_jobs_flag(args)
        || jobs_in_args(args)
        || env("CARGO_BUILD_JOBS").is_some_and(|v| !v.is_empty())
        || jobs_in_config_files(cwd, cargo_home)
}

/// Insert `-j <jobs>` right after the subcommand (`build -j 24 --release`).
/// Arguments are returned unchanged when the user gave their own `-j`, the
/// subcommand does not take one, or there is no subcommand.
pub fn insert_jobs(args: &[String], jobs: u32) -> Vec<String> {
    let Some(i) = subcommand_index(args) else {
        return args.to_vec();
    };
    if !JOBS_COMMANDS.contains(&args[i].as_str()) || has_jobs_flag(&args[i + 1..]) {
        return args.to_vec();
    }
    let mut out = args.to_vec();
    out.insert(i + 1, "-j".to_string());
    out.insert(i + 2, jobs.to_string());
    out
}

/// Local slots plus the free slots of every peer that reported a status.
pub fn farm_jobs(
    local_slots: u32,
    peers: &[(crate::proto::PeerInfo, Option<crate::proto::Status>)],
) -> u32 {
    let remote: u32 = peers
        .iter()
        .filter_map(|(_, s)| s.as_ref())
        .filter(|s| s.accepting)
        .map(|s| s.slots_total.saturating_sub(s.slots_busy))
        .sum();
    local_slots.saturating_add(remote).clamp(1, MAX_JOBS)
}

/// True for a program that is crabfarm itself: chaining to it would loop.
pub fn is_crabfarm(program: &str, me: Option<&Path>) -> bool {
    let p = Path::new(program);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if stem == "crabfarm" {
        return true;
    }
    match (std::fs::canonicalize(p), me.map(std::fs::canonicalize)) {
        (Ok(a), Some(Ok(b))) => a == b,
        _ => false,
    }
}

/// `build.rustc-wrapper` of one config file. `Some("")` means the file sets it
/// to the empty string (which switches a wrapper from further out off).
fn wrapper_in_config(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
    let v = table
        .get("build")?
        .as_table()?
        .get("rustc-wrapper")?
        .as_str()?
        .to_string();
    // A path with a directory part is relative to the directory that holds
    // the `.cargo` folder (cargo reference, "config-relative paths").
    if v.contains(['/', '\\']) && !Path::new(&v).is_absolute() {
        let base = file.parent()?.parent()?;
        return Some(base.join(&v).to_string_lossy().into_owned());
    }
    Some(v)
}

/// True when a `--config` value is a `KEY=VALUE` setting (a dotted key made of
/// key characters before the first `=`), false when it is the path of a config
/// file, which may contain `=` in its name but then also `/`, `\` or `:`.
fn is_config_setting(value: &str) -> bool {
    value.split_once('=').is_some_and(|(k, _)| {
        let k = k.trim();
        !k.is_empty()
            && k.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '"' | '\''))
    })
}

/// `build.rustc-wrapper` given with `--config` on the command line, as cargo
/// applies the options: in order, so the LAST one that sets the key wins, whether
/// it is a `--config build.rustc-wrapper="x"` setting or a `--config <file>`
/// (a path, relative to `cwd`; the file's own relative wrapper path follows the
/// rule for config files). `Some("")` is an explicit "no wrapper".
fn wrapper_in_args(args: &[String], cwd: &Path) -> Option<String> {
    let mut found = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        let value = if a == "--config" {
            i += 1;
            args.get(i).map(String::as_str)
        } else {
            a.strip_prefix("--config=")
        };
        if let Some(value) = value {
            if is_config_setting(value) {
                if let Some((k, v)) = value.split_once('=')
                    && k.trim() == "build.rustc-wrapper"
                    && let Ok(doc) = toml::from_str::<toml::Table>(&format!("v = {}", v.trim()))
                    && let Some(w) = doc.get("v").and_then(|v| v.as_str())
                {
                    found = Some(w.to_string());
                }
            } else if let Some(w) = wrapper_in_config(&cwd.join(value)) {
                found = Some(w);
            }
        }
        i += 1;
    }
    found
}

/// The rustc wrapper that cargo would use without crabfarm, in cargo's order:
/// the `RUSTC_WRAPPER` variable, `--config build.rustc-wrapper=`, the
/// `CARGO_BUILD_RUSTC_WRAPPER` variable, then `build.rustc-wrapper` of the
/// `.cargo/config.toml` files from `cwd` up to the root (the nearest wins) and
/// of `<CARGO_HOME>/config.toml`. (`cargo config get` is nightly-only, so the
/// files are read here.) An empty value, as in cargo, means no wrapper; the
/// program that is crabfarm itself is never returned.
pub fn find_inner_wrapper(
    args: &[String],
    cwd: &Path,
    cargo_home: Option<&Path>,
    env: &dyn Fn(&str) -> Option<OsString>,
    me: Option<&Path>,
) -> Option<String> {
    effective_wrapper(args, cwd, cargo_home, env)
        .map(|(w, _)| w)
        .filter(|w| !w.is_empty() && !is_crabfarm(w, me))
}

/// Where cargo takes its rustc wrapper from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WrapperSource {
    /// An environment variable (`RUSTC_WRAPPER`, `CARGO_BUILD_RUSTC_WRAPPER`).
    Env(&'static str),
    CommandLine,
    File(PathBuf),
}

/// The rustc wrapper cargo uses, crabfarm included, and where it comes from,
/// in the order of [`find_inner_wrapper`]. `Some(("", _))` is an explicit
/// "no wrapper".
pub fn effective_wrapper(
    args: &[String],
    cwd: &Path,
    cargo_home: Option<&Path>,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Option<(String, WrapperSource)> {
    let var = |n: &'static str| {
        env(n)
            .and_then(|v| v.into_string().ok())
            .map(|v| (v, WrapperSource::Env(n)))
    };
    // A set but empty RUSTC_WRAPPER switches a configured wrapper off, as in cargo.
    var("RUSTC_WRAPPER")
        .or_else(|| wrapper_in_args(args, cwd).map(|w| (w, WrapperSource::CommandLine)))
        .or_else(|| var("CARGO_BUILD_RUSTC_WRAPPER"))
        .or_else(|| {
            let mut dirs: Vec<PathBuf> = cwd.ancestors().map(|d| d.join(".cargo")).collect();
            dirs.extend(cargo_home.map(Path::to_path_buf));
            dirs.iter().find_map(|d| {
                ["config.toml", "config"].iter().find_map(|f| {
                    let file = d.join(f);
                    wrapper_in_config(&file).map(|w| (w, WrapperSource::File(file)))
                })
            })
        })
}

/// Ask the node for its status, including compatible protocol-7 observations.
/// `None` means unavailable, not necessarily that the node is stopped.
pub fn query_status(data_dir: &std::path::Path) -> Option<Message> {
    let crate::status::StatusReply {
        local,
        peers,
        counters,
    } = crate::status::query_status(data_dir)?;
    Some(Message::FarmStatus {
        local,
        peers,
        counters,
    })
}
pub fn query_activity(data_dir: &Path) -> Option<Vec<crate::proto::JobActivity>> {
    crate::status::query_activity(data_dir)
}

/// The arguments for [`run`] when this process is `cargo-crabfarm`: cargo
/// calls `cargo-crabfarm crabfarm <args>` for `cargo crabfarm <args>`, so the
/// program name and that one inserted `crabfarm` are dropped. Started by hand
/// without it (`cargo-crabfarm build`), the arguments are taken as they are.
pub fn args_from_cargo_subcommand(argv: &[String]) -> Vec<String> {
    let rest = argv.get(1..).unwrap_or_default();
    match rest.first() {
        Some(first) if first == "crabfarm" => rest[1..].to_vec(),
        _ => rest.to_vec(),
    }
}

/// The program cargo must use as `RUSTC_WRAPPER`: this executable, or, when
/// this is `cargo-crabfarm`, the `crabfarm` next to it (only that one acts
/// as a wrapper).
fn wrapper_exe() -> std::io::Result<PathBuf> {
    let me = std::env::current_exe()?;
    let is_subcommand = me
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("cargo-crabfarm"));
    if !is_subcommand {
        return Ok(me);
    }
    let sibling = me.with_file_name(format!("crabfarm{}", std::env::consts::EXE_SUFFIX));
    if sibling.is_file() {
        Ok(sibling)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} is missing next to cargo-crabfarm", sibling.display()),
        ))
    }
}

pub fn run(args: &[String]) -> i32 {
    run_os(&args.iter().map(OsString::from).collect::<Vec<_>>())
}

/// Preserve platform-native arguments, including non-UTF-8 Unix paths.
pub fn run_os(raw_args: &[OsString]) -> i32 {
    let Ok(data_dir) = config::data_dir() else {
        eprintln!("crabfarm: cannot find the data directory");
        return 1;
    };
    let cfg = Config::load(&data_dir).unwrap_or_default();
    let text_args = raw_args
        .iter()
        .map(|a| a.to_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>();
    let args = text_args.as_deref().unwrap_or(&[]);
    let mut cargo_args = raw_args.to_vec();
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".cargo")));
    let cwd = std::env::current_dir().unwrap_or_default();
    let user_jobs = text_args.is_none()
        || user_set_jobs(args, &cwd, cargo_home.as_deref(), &|n| std::env::var_os(n));
    let report = build_report::enabled(args, std::env::var_os("CRABFARM_BUILD_REPORT").as_deref());
    let initial_status = crate::status::query_status(&data_dir);
    match &initial_status {
        Some(status) => {
            if !user_jobs {
                let active = status.effective_settings(&cfg);
                cargo_args = insert_jobs(args, farm_jobs(active.local_slots, &status.peers))
                    .iter()
                    .map(OsString::from)
                    .collect();
            }
        }
        _ => {
            eprintln!(
                "crabfarm: node is not running, building locally. Start it with `crabfarm node` in another terminal."
            );
        }
    }
    let exe = match wrapper_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("crabfarm: cannot find my own executable: {e}");
            return 1;
        }
    };
    let real = std::env::var_os("CRABFARM_REAL_CARGO")
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(|| crate::route::real_cargo(&data_dir));
    let real = match real {
        Ok(path) => path,
        Err(_) => {
            eprintln!("crabfarm: cannot resolve underlying Cargo; check crabfarm route status");
            return 1;
        }
    };
    if !real.is_file()
        || real
            .parent()
            .is_some_and(|p| p.join("install.json").is_file())
    {
        eprintln!("crabfarm: invalid underlying Cargo; reinstall routing");
        return 1;
    }
    let mut cargo = Command::new(real);
    cargo.env_remove("CRABFARM_REAL_CARGO");
    cargo.env("CRABFARM_BUILD_REPORT", if report { "1" } else { "0" });
    cargo.args(&cargo_args).env("RUSTC_WRAPPER", &exe);
    if std::env::var_os(REPO_NAME_ENV).is_none()
        && let Some(root) = crate::route::target_dir(&cwd, raw_args)
        && let Some(name) = repo_name_for(&root)
    {
        cargo.env(REPO_NAME_ENV, name);
    }
    // A wrapper that was in place before (sccache, ...) keeps working for the
    // runs that happen on this machine (CF-19).
    if let Some(inner) = find_inner_wrapper(
        args,
        &cwd,
        cargo_home.as_deref(),
        &|n| std::env::var_os(n),
        Some(&exe),
    ) {
        cargo.env(INNER_WRAPPER_ENV, inner);
    }
    let start = Instant::now();
    let result = crate::route::wait(&mut cargo);
    if report && result.is_ok() {
        let elapsed = start.elapsed();
        let final_status = initial_status
            .as_ref()
            .and_then(|_| crate::status::query_status(&data_dir));
        let text = build_report::format(elapsed, initial_status.as_ref(), final_status.as_ref());
        let _ = std::io::stderr().write_all(text.as_bytes());
        if report_history::save(&data_dir, &text).is_err() {
            let _ = writeln!(
                std::io::stderr(),
                "crabfarm: build report history could not be saved"
            );
        }
    }
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("crabfarm: could not run cargo: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests;
