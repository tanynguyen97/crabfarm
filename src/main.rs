//! crabfarm CLI. Wrapper mode is detected before clap parsing: cargo calls
//! `crabfarm <path-to-rustc> <args...>` when crabfarm is `RUSTC_WRAPPER`.

use anyhow::Context;
use clap::Parser;

#[path = "main/cli.rs"]
mod cli;
#[path = "main/inspect.rs"]
mod inspect;
#[path = "main/routes.rs"]
mod routes;
#[path = "main/settings.rs"]
mod settings;
#[path = "main/setup.rs"]
mod setup;
use cli::{CacheCmd, Cli, Cmd, FarmCmd};
use crabfarm::config::{self, Config};
use crabfarm::farm::{self, JoinCode};
use crabfarm::{cargo_cmd, node, status, wrapper};
use crabfarm_management::farm_admin;
use setup::{disable_cmd, enable_cmd, path_cmd, service_cmd, start_node_after_setup};
use std::path::{Path, PathBuf};

fn doctor_project(path: Option<PathBuf>, maintain: bool) -> anyhow::Result<i32> {
    use crabfarm::doctor::{Level, diagnose, gather_for_project, render};
    let home = config::data_dir()?;
    let path = path.map(std::path::absolute).transpose()?;
    if maintain {
        let result = crabfarm::doctor::maintain(&home, path.as_deref(), &std::env::current_exe()?)?;
        print!("{}", render(&result.findings));
        println!("{} repair(s), {} failed.", result.repaired, result.failed);
        return Ok(i32::from(
            result.blocked
                || result.failed > 0
                || result.findings.iter().any(|f| f.level == Level::Problem),
        ));
    }
    let findings = diagnose(&gather_for_project(&home, path.as_deref())?);
    print!("{}", render(&findings));
    Ok(i32::from(
        findings.iter().any(|f| f.level == Level::Problem),
    ))
}

fn is_wrapper_invocation(arg1: &str) -> bool {
    let stem = Path::new(arg1)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    stem == "rustc" || stem == "clippy-driver"
}

fn main() {
    if let Ok(exe) = std::env::current_exe()
        && exe.file_stem().is_some_and(|s| s == "cargo")
    {
        let args = std::env::args_os().skip(1).collect::<Vec<_>>();
        let code = crabfarm::route::dispatch(&exe, &args).unwrap_or_else(|_| {
            eprintln!("crabfarm: Cargo dispatcher unavailable; run crabfarm route install or use Rustup's Cargo directly");
            1
        });
        std::process::exit(code);
    }
    let raw: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if raw
        .get(1)
        .and_then(|a| a.to_str())
        .is_some_and(is_wrapper_invocation)
    {
        let argv = raw
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        std::process::exit(wrapper::run(&argv[1], &argv[2..]));
    }
    let code = match real_main() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("crabfarm: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

fn stop_cmd() -> anyhow::Result<i32> {
    let data_dir = config::data_dir()?;
    if crabfarm::daemon::stop_node(&data_dir, crabfarm::daemon::STOP_TIMEOUT)? {
        println!("The node has stopped.");
    } else {
        println!("No node is running.");
    }
    Ok(0)
}

fn start_cmd(restart: bool) -> anyhow::Result<i32> {
    use crabfarm_management::{daemon, service};
    let home = config::data_dir()?;
    anyhow::ensure!(
        farm::has_identity(&home),
        "join or create a farm before starting the node"
    );
    if !restart && daemon::node_running(&home) {
        println!("A node already owns this data home. Check `crabfarm status` for readiness.");
        return Ok(0);
    }
    let target = service::current_target()?;
    if restart {
        daemon::stop_node(&home, daemon::STOP_TIMEOUT)?;
    }
    match daemon::request_start(&home, &target.daemon)? {
        daemon::Launch::Requested => {
            println!("Node start requested. Check `crabfarm status` for readiness.")
        }
        daemon::Launch::HomeAlreadyOwned => {
            println!("This data home is already owned. Check `crabfarm status`.")
        }
    }
    Ok(0)
}

fn absolute(path: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    Ok(match path {
        Some(path) => std::path::absolute(path)?,
        None => std::env::current_dir()?,
    })
}

fn cache_cmd(cmd: CacheCmd) -> anyhow::Result<i32> {
    use crabfarm_management::{cache_admin, ccache, shell};
    match cmd {
        CacheCmd::Stats => return Ok(status::cache_stats()),
        CacheCmd::Clear => return Ok(status::cache_clear()),
        CacheCmd::Path => println!("{}", ccache::try_root_dir(&config::data_dir()?)?.display()),
        CacheCmd::Open => {
            let path = ccache::try_root_dir(&config::data_dir()?)?;
            std::fs::create_dir_all(&path)?;
            shell::open_directory(&path)?;
        }
        CacheCmd::Relocate { path, migrate, .. } => {
            let mode = if migrate {
                cache_admin::ChangeMode::Migrate
            } else {
                cache_admin::ChangeMode::Empty
            };
            cache_admin::change_location(&config::data_dir()?, &absolute(Some(path))?, mode)
                .context("could not relocate the cache; the node must be stopped")?;
            println!(
                "Cache folder changed. The original folder was retained; the node was not started."
            );
        }
    }
    Ok(0)
}

fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("start async runtime")
}

fn real_main() -> anyhow::Result<i32> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Remote {
            peer,
            action,
            id,
            json,
            symbols,
            runtime: dlls,
            release,
            bin,
        } => {
            use cli::RemoteAction::*;
            use crabfarm_management::{proto::CargoAction, remote_build};
            let action = match action {
                Check => CargoAction::Check,
                Build => CargoAction::Build,
                Test => CargoAction::Test,
                Clippy => CargoAction::Clippy,
                Status | Cancel => {
                    anyhow::ensure!(
                        !release && !json && !symbols && bin.is_none() && dlls.is_empty(),
                        "unexpected build options"
                    );
                    return runtime()?.block_on(remote_build::query(
                        &peer,
                        &id.context("provide build ID")?,
                        matches!(action, Cancel),
                    ));
                }
            };
            anyhow::ensure!(id.is_none(), "unexpected build ID");
            runtime()?.block_on(remote_build::submit(
                &peer,
                remote_build::Options {
                    action,
                    release,
                    bin,
                    json,
                    symbols,
                    runtime: dlls,
                    args: vec![],
                },
            ))
        }
        Cmd::Ui { quit } => {
            let exe = std::env::current_exe()?;
            let home = config::data_dir()?;
            if quit {
                let ui = crabfarm_management::ui::companion_path(&exe)?;
                // Bounded: an unresponsive UI must not hang an uninstall.
                let still_running = crabfarm_management::ui::Instance::request_quit(
                    &home,
                    &ui,
                    std::time::Duration::from_secs(15),
                );
                if still_running {
                    anyhow::bail!(
                        "the running companion UI did not quit; quit it from the tray, then retry"
                    );
                }
                println!("No running companion UI to quit.");
            } else {
                crabfarm_management::ui::launch(&exe)?;
            }
            Ok(0)
        }
        Cmd::Route { cmd, path } => routes::run(cmd, path),
        Cmd::Cargo { args } => Ok(cargo_cmd::run_os(&args)),
        Cmd::Status { json: true, .. } => inspect::status_json(),
        Cmd::Status { watch: false, .. } => Ok(status::run()),
        Cmd::Status {
            watch: true,
            interval,
            ..
        } => Ok(status::run_watch(
            interval.unwrap_or(status::DEFAULT_WATCH_INTERVAL),
        )),
        Cmd::Activity(args) => inspect::activity(args),
        Cmd::Machines { cmd } => inspect::machines(cmd),
        Cmd::Settings { cmd } => settings::run(cmd),
        Cmd::Doctor {
            dump: true,
            out,
            log_lines,
            ..
        } => crabfarm::doctor::run_dump(
            out.as_deref(),
            log_lines.unwrap_or(crabfarm::doctor::DEFAULT_DUMP_LOG_LINES),
        ),
        Cmd::Doctor { path, maintain, .. } if path.is_some() || maintain => {
            doctor_project(path, maintain)
        }
        Cmd::Doctor { fix, .. } => crabfarm::doctor::run(fix),
        Cmd::Update { check, pre, force } => {
            crabfarm::update::run(crabfarm::update::Options { check, pre, force })
        }
        Cmd::Cache { cmd } => cache_cmd(cmd),
        Cmd::Node { stop: true, .. } => stop_cmd(),
        Cmd::Node { start: true, .. } => start_cmd(false),
        Cmd::Node { restart: true, .. } => start_cmd(true),
        Cmd::Node { .. } => {
            crabfarm::daemon::run_node()?;
            Ok(0)
        }
        Cmd::Service { cmd } => service_cmd(cmd),
        Cmd::Path { cmd } => path_cmd(cmd),
        Cmd::Enable {
            global,
            jobs,
            force,
        } => enable_cmd(global, jobs, force),
        Cmd::Disable {
            global,
            this_install_only,
        } => disable_cmd(global, this_install_only),
        Cmd::Farm { cmd } => farm_cmd(cmd),
    }
}

fn farm_cmd(cmd: FarmCmd) -> anyhow::Result<i32> {
    let data_dir = config::data_dir()?;
    let cfg = Config::load(&data_dir)?;
    match cmd {
        FarmCmd::Addresses => {
            for address in farm_admin::invite_addresses(
                &data_dir,
                &cfg.listen,
                crabfarm_management::daemon::node_running(&data_dir),
            ) {
                println!("{}", inspect::clean(&address));
            }
            Ok(0)
        }
        FarmCmd::Create { name } => {
            let name = name.unwrap_or_else(|| cfg.node_name.clone());
            let id = farm_admin::create(&data_dir, &name)?;
            println!(
                "Created farm {} with this machine as `{}`.",
                id.short_farm_id(),
                id.node_name
            );
            start_node_after_setup();
            println!(
                "Next: make sure the node runs (`crabfarm service status`; `crabfarm node` starts it in this terminal), then `crabfarm farm invite` to add a machine."
            );
            Ok(0)
        }
        FarmCmd::Invite { addr } => {
            let id = farm::load(&data_dir)?
                .context("this machine is not in a farm: run `crabfarm farm create` first")?;
            anyhow::ensure!(
                id.ca_key_der.is_some(),
                "only the machine that created the farm can invite (P1)"
            );
            let addr = match addr {
                Some(a) => a,
                None => default_invite_addr(&data_dir, &cfg)?,
            };
            let code = farm_admin::invite(&data_dir, addr)?;
            println!("{}", code.encode());
            eprintln!(
                "Valid for 10 minutes, single use. On the new machine run:\n  crabfarm farm join <code>"
            );
            Ok(0)
        }
        FarmCmd::Join { code, name } => {
            let code = JoinCode::parse(&code)?;
            let name = name.unwrap_or_else(|| cfg.node_name.clone());
            let rt = runtime()?;
            let id = rt.block_on(farm_admin::join(&data_dir, &name, &code))?;
            println!("Joined farm {} as `{}`.", id.short_farm_id(), id.node_name);
            start_node_after_setup();
            println!(
                "Next: make sure the node runs (`crabfarm service status`; `crabfarm node` starts it in this terminal), then run `crabfarm enable` in a Rust project."
            );
            Ok(0)
        }
        FarmCmd::Leave { yes } => leave_cmd(&data_dir, yes),
    }
}

fn leave_cmd(data_dir: &Path, yes: bool) -> anyhow::Result<i32> {
    use crabfarm::daemon;
    if !farm::has_identity(data_dir) {
        println!("This machine is not in a farm; nothing to leave.");
        return Ok(0);
    }
    let farm_id = farm::load(data_dir)
        .ok()
        .flatten()
        .map(|id| id.short_farm_id());
    let named = farm_id
        .as_deref()
        .map(|f| format!("farm {f}"))
        .unwrap_or_else(|| "its farm".into());
    if farm::holds_ca_key(data_dir) && !yes {
        eprintln!(
            "This machine created {named}. After leaving, nobody can invite to that farm any more: \
             every machine that joined it must also run `crabfarm farm leave` and join a new farm.\n\
             Run `crabfarm farm leave --yes` to go ahead."
        );
        return Ok(1);
    }
    if daemon::stop_node(data_dir, daemon::STOP_TIMEOUT)? {
        println!("Stopped the node.");
    }
    // Held while the files move, so no node can start on a half-moved identity.
    let _lock = node::NodeLock::acquire(data_dir)
        .context("the node is still running; stop it with `crabfarm node --stop` and try again")?;
    let Some(backup) = farm::leave(data_dir)? else {
        println!("This machine is not in a farm; nothing to leave.");
        return Ok(0);
    };
    println!(
        "Left {named}. The old identity is kept in {} (delete it once you are sure).",
        backup.display()
    );
    println!(
        "Next: `crabfarm farm join <code>` with a code from `crabfarm farm invite` on the farm's first machine, or `crabfarm farm create` for a new farm."
    );
    Ok(0)
}

/// First LAN IPv4 of this machine plus the node's port: the one written by a
/// running node (`listen.addr`), else the configured one.
fn default_invite_addr(data_dir: &Path, cfg: &Config) -> anyhow::Result<String> {
    let listen = std::fs::read_to_string(data_dir.join("listen.addr"))
        .unwrap_or_else(|_| cfg.listen.clone());
    let port = listen
        .trim()
        .rsplit(':')
        .next()
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|p| *p != 0)
        .context("cannot tell the listen port; pass --addr host:port")?;
    let ip = node::lan_ipv4s()
        .into_iter()
        .next()
        .context("no LAN address found; pass --addr host:port")?;
    Ok(format!("{ip}:{port}"))
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
