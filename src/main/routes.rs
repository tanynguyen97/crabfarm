//! Repository inventory and routing commands.

use super::{absolute, cli::RouteCmd, inspect::clean};
use crabfarm_management::{config, repositories, route};
use serde_json::json;
use std::path::PathBuf;

pub(super) fn run(cmd: RouteCmd, path: Option<PathBuf>) -> anyhow::Result<i32> {
    let home = config::data_dir()?;
    if matches!(
        cmd,
        RouteCmd::List { .. } | RouteCmd::Install | RouteCmd::Uninstall
    ) {
        anyhow::ensure!(
            path.is_none(),
            "this command does not take a repository path"
        );
    }
    let cwd = absolute(path)?;
    match cmd {
        RouteCmd::Remote { peer } => {
            route::set_remote(&home, &cwd, &peer)?;
        }
        RouteCmd::Migrate { yes } => {
            let migration = route::preview_migration(&home, &cwd)?;
            println!(
                "Retired Remote Build route: {} (former coordinator: {}).",
                clean(&migration.repository().to_string_lossy()),
                clean(migration.coordinator())
            );
            println!(
                "Wrapper routing allows subsequent builds to run locally in all current and future worktrees."
            );
            if yes {
                route::migrate_to_wrapper(&home, &migration)?;
                println!("Wrapper route saved. No build was started and no project files changed.");
            } else {
                if !route::dispatcher_blocks_legacy(&home) {
                    println!("Refresh the Cargo dispatcher with `crabfarm route install` first.");
                }
                println!("No changes made. Repeat with `--yes` for this repository to confirm.");
            }
        }
        RouteCmd::Install => println!("{}", route::install(&home, &std::env::current_exe()?)?),
        RouteCmd::Uninstall => println!("{}", route::uninstall(&home)?),
        RouteCmd::Enable | RouteCmd::Disable => {
            route::set_enabled(&home, &cwd, matches!(cmd, RouteCmd::Enable))?;
            println!("Routing saved for all worktrees. No project files changed.");
            println!("{}", route::status(&home, &cwd).summary());
        }
        RouteCmd::Status { json } => {
            let status = route::status(&home, &cwd);
            let (approval, profile) = ("unavailable", status.approval.profile());
            if json {
                println!(
                    "{}",
                    json!({
                        "installed": status.installed, "on_path": status.on_path,
                        "registered": status.registered, "coordinator": status.coordinator,
                        "route_kind": route_kind(status.registered, status.coordinator.is_some()),
                        "dispatcher_blocks_legacy": route::dispatcher_blocks_legacy(&home),
                        "approval": approval, "profile": profile, "remote_capable": status.remote_capable,
                    "bypassed": status.bypassed, "common_dir": status.common_dir.as_deref().map(std::path::Path::to_string_lossy),
                    })
                );
            } else {
                println!("{}", status.summary());
                if let Some(peer) = status.coordinator {
                    println!("Former Remote Build coordinator: {}", clean(&peer));
                }
                if let Some(common) = status.common_dir {
                    println!("Git common directory: {}", common.display());
                }
                println!("Cannot verify shell aliases/functions or absolute IDE Cargo paths.");
            }
        }
        RouteCmd::List { json } => {
            let entries = repositories::list(&home)?;
            if json {
                let rows: Vec<_> = entries
                    .iter()
                    .map(|r| {
                        json!({
                        "path": r.path.to_string_lossy(), "enabled": r.enabled, "available": r.available,
                            "coordinator": r.coordinator,
                            "route_kind": route_kind(r.enabled, r.coordinator.is_some()),
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string(&rows)?);
            } else if entries.is_empty() {
                println!(
                    "No known repositories. Use `crabfarm route remember` in a Git repository."
                );
            } else {
                for r in entries {
                    let mode = match r.coordinator {
                        Some(peer) => format!("retired Remote Build: {}", clean(&peer)),
                        None if r.enabled => "wrapper".into(),
                        None => "disabled".into(),
                    };
                    let availability = if r.available { "" } else { " (unavailable)" };
                    println!("{mode}{availability}\t{}", clean(&r.path.to_string_lossy()));
                }
            }
        }
        RouteCmd::Remember => {
            repositories::remember(&home, &cwd)?;
            println!("Repository remembered. Routing was not changed.");
        }
        RouteCmd::Test { demo } => {
            println!(
                "{}",
                repositories::test(&home, &cwd, &std::env::current_exe()?, demo)?
            );
        }
    }
    Ok(0)
}

fn route_kind(registered: bool, retired: bool) -> &'static str {
    match (registered, retired) {
        (_, true) => "legacy_remote",
        (true, false) => "wrapper",
        (false, false) => "disabled",
    }
}
