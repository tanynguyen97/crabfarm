use super::Reply;
use crabfarm::doctor;

pub(super) fn align_user_path() -> anyhow::Result<Reply> {
    #[cfg(windows)]
    {
        use anyhow::Context;
        use crabfarm::pathenv::{self, Change};
        let cli = super::cli_executable()?;
        anyhow::ensure!(cli.is_file(), "Crabfarm CLI unavailable");
        let folder = cli
            .parent()
            .and_then(|p| p.to_str())
            .context("Invalid CLI folder")?;
        let change = pathenv::add(&mut pathenv::RegistryEnv, folder)?;
        Ok(Reply::UserPathAligned(match change {
            Change::Changed | Change::Reordered => {
                "User PATH updated. Reopen Crabfarm from Explorer and run Check only again. System PATH entries can still take precedence."
            }
            Change::Unchanged => {
                "This install already has priority in user PATH. Reopen Crabfarm from Explorer. If the warning persists, another install may be earlier in system PATH."
            }
        }))
    }
    #[cfg(not(windows))]
    anyhow::bail!("Editing user PATH is only supported on Windows")
}

pub(super) fn gather(
    dir: &std::path::Path,
    repository: Option<&std::path::Path>,
) -> anyhow::Result<Reply> {
    let facts = doctor::gather_for_project(dir, repository)?;
    if let Some(path) = repository.filter(|path| crabfarm::route::common_dir(path).is_some()) {
        crabfarm::repositories::remember(dir, path)?;
    }
    Ok(Reply::Diagnostics {
        findings: routing_findings(doctor::diagnose(&facts), facts.routing.as_ref()),
        routing: facts.routing,
    })
}

pub(super) fn maintain(
    dir: &std::path::Path,
    repository: Option<&std::path::Path>,
) -> anyhow::Result<Reply> {
    let mut result = doctor::maintain(dir, repository, &super::cli_executable()?)?;
    result.findings = routing_findings(result.findings, result.routing.as_ref());
    if !result.blocked
        && let Some(path) = repository.filter(|path| crabfarm::route::common_dir(path).is_some())
    {
        crabfarm::repositories::remember(dir, path)?;
    }
    Ok(Reply::Maintenance(result))
}

fn routing_findings(
    mut findings: Vec<doctor::Finding>,
    routing: Option<&crabfarm::route::Status>,
) -> Vec<doctor::Finding> {
    if let Some(status) = routing.filter(|status| status.coordinator.is_some()) {
        for finding in findings.iter_mut().filter(|f| f.text == status.summary()) {
            finding.level = doctor::Level::Warn;
            finding.text = "Wrapper routing unavailable for this repository.".into();
            finding.hint = Some("Check the configuration with `crabfarm route status`.".into());
        }
    }
    findings
}
