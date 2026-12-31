//! Explicit maintenance shared by desktop setup and other management clients.
use super::{Facts, Finding, Fix, Level, diagnose};
use std::path::Path;

pub struct Maintenance {
    pub findings: Vec<Finding>,
    pub routing: Option<crate::route::Status>,
    pub repaired: usize,
    pub failed: usize,
    /// An install conflict stopped maintenance before any changes were made.
    pub blocked: bool,
}

/// Repair local runtime issues and, only when a repository is supplied, opt that
/// repository into Cargo routing. A different CLI on PATH blocks all changes.
/// Startup settings remain an independent opt-in.
pub fn maintain(
    data_dir: &Path,
    repository: Option<&Path>,
    cli: &Path,
) -> anyhow::Result<Maintenance> {
    maintain_with(&mut Local {
        data_dir,
        repository,
        cli,
    })
}

#[derive(Default)]
struct RepositorySetup {
    repaired: usize,
    failed: bool,
}

trait Host {
    fn validate(&self) -> anyhow::Result<()>;
    fn gather(&mut self) -> anyhow::Result<Facts>;
    fn setup_repository(&mut self) -> RepositorySetup;
    fn repair(&mut self, fix: Fix, exe: &Path) -> anyhow::Result<()>;
}

struct Local<'a> {
    data_dir: &'a Path,
    repository: Option<&'a Path>,
    cli: &'a Path,
}

impl Host for Local<'_> {
    fn validate(&self) -> anyhow::Result<()> {
        if let Some(path) = self.repository {
            anyhow::ensure!(
                path.is_absolute() && path.is_dir(),
                "choose an absolute repository directory"
            );
            anyhow::ensure!(
                crate::route::common_dir(path).is_some(),
                "choose a Git repository"
            );
            anyhow::ensure!(self.cli.is_file(), "Crabfarm CLI unavailable");
        }
        Ok(())
    }

    fn gather(&mut self) -> anyhow::Result<Facts> {
        super::gather_for_project(self.data_dir, self.repository)
    }

    fn setup_repository(&mut self) -> RepositorySetup {
        let Some(path) = self.repository else {
            return RepositorySetup::default();
        };
        let status = crate::route::status(self.data_dir, path);
        let mut repaired = 0;
        if !status.installed {
            if crate::route::install(self.data_dir, self.cli).is_err() {
                return RepositorySetup {
                    repaired,
                    failed: true,
                };
            }
            repaired += 1;
        }
        if !status.registered {
            if crate::route::set_enabled(self.data_dir, path, true).is_err() {
                return RepositorySetup {
                    repaired,
                    failed: true,
                };
            }
            repaired += 1;
        }
        match super::esbuild::pin_repo_esbuild(self.data_dir, path) {
            Ok(true) => repaired += 1,
            Ok(false) => {}
            Err(_) => {
                return RepositorySetup {
                    repaired,
                    failed: true,
                };
            }
        }
        RepositorySetup {
            repaired,
            failed: false,
        }
    }

    fn repair(&mut self, fix: Fix, exe: &Path) -> anyhow::Result<()> {
        super::apply(fix, self.data_dir, exe).map(|_| ())
    }
}

fn maintain_with(host: &mut impl Host) -> anyhow::Result<Maintenance> {
    // Reject invalid input before any installation, registration or node start.
    host.validate()?;
    let before = host.gather()?;
    if super::diagnosis::install_conflict(&before).is_some() {
        let mut findings = diagnose(&before);
        findings.push(
            super::f(
                Level::Problem,
                "Maintenance stopped: another crabfarm install is on PATH. No changes made.",
            )
            .hint("Open the UI from the install you want to use, align PATH with that install, then restart the app and retry."),
        );
        return Ok(Maintenance {
            findings,
            routing: before.routing,
            repaired: 0,
            failed: 0,
            blocked: true,
        });
    }
    let setup = host.setup_repository();
    let mut repaired = setup.repaired;
    let mut failures = Vec::new();
    if setup.failed {
        failures.push(
            super::f(Level::Problem, "Repository setup could not be completed.")
                .hint("Check that Crabfarm and Cargo are installed, then run maintenance again."),
        );
    }
    let mut fixes = Vec::new();
    for fix in diagnose(&before).iter().filter_map(|f| f.fix) {
        // Never repoint an existing startup entry at a development UI install.
        if fix != Fix::RepairAutostart && !fixes.contains(&fix) {
            fixes.push(fix);
        }
    }
    for &fix in &fixes {
        match host.repair(fix, &before.exe) {
            Ok(()) => repaired += 1,
            Err(_) => failures.push(
                super::f(
                    Level::Problem,
                    match fix {
                        Fix::StartNode => {
                            "The node could not be started or did not answer in time."
                        }
                        Fix::ClearUnresponsive => {
                            "The temporary connection delay could not be cleared."
                        }
                        Fix::RepairAutostart => unreachable!(),
                    },
                )
                .hint("Review the remaining checks, then run maintenance again."),
            ),
        }
    }
    let mut after = host.gather()?;
    // Starting a stopped node can make a pre-existing skip marker repairable.
    // Complete that dependent repair in this click, rather than asking for another.
    if !fixes.contains(&Fix::ClearUnresponsive)
        && diagnose(&after)
            .iter()
            .any(|f| f.fix == Some(Fix::ClearUnresponsive))
    {
        match host.repair(Fix::ClearUnresponsive, &after.exe) {
            Ok(()) => {
                repaired += 1;
                after = host.gather()?;
            }
            Err(_) => failures.push(super::f(
                Level::Problem,
                "The temporary connection delay could not be cleared.",
            )),
        }
    }
    let mut findings = diagnose(&after);
    let failed = failures.len();
    findings.extend(failures);
    Ok(Maintenance {
        findings,
        routing: after.routing,
        repaired,
        failed,
        blocked: false,
    })
}

#[cfg(test)]
mod tests;
