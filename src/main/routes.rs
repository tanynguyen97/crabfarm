//! Repository inventory and routing commands.

use super::{absolute, cli::RouteCmd, inspect::clean};
use crabfarm_management::{config, remote_build::Approval, repositories, route};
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
            println!(
                "Remote Build coordinator: {} (all worktrees; no local fallback)",
                clean(&peer)
            );
            println!("{}", route::status(&home, &cwd).summary());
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
            let (approval, profile) = match status.approval {
                Approval::Approved(profile) => ("approved", Some(profile.label())),
                Approval::NotApproved => ("not_approved", None),
                Approval::Unavailable => ("unavailable", None),
            };
            if json {
                println!(
                    "{}",
                    json!({
                        "installed": status.installed, "on_path": status.on_path,
                        "registered": status.registered, "coordinator": status.coordinator,
                        "approval": approval, "profile": profile, "remote_capable": status.remote_capable,
                    "bypassed": status.bypassed, "common_dir": status.common_dir.as_deref().map(std::path::Path::to_string_lossy),
                    })
                );
            } else {
                println!("{}", status.summary());
                if let Some(peer) = status.coordinator {
                    println!(
                        "Remote Build coordinator: {} (no local fallback)",
                        clean(&peer)
                    );
                    println!(
                        "Workspace approval: {approval}{}",
                        profile.map_or(String::new(), |p| format!(" ({p})"))
                    );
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
                        Some(peer) => format!("remote: {}", clean(&peer)),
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
