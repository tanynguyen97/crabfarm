use super::Reply;
use crabfarm::doctor;

pub(super) fn gather(
    dir: &std::path::Path,
    repository: Option<&std::path::Path>,
) -> anyhow::Result<Reply> {
    let facts = doctor::gather_for_project(dir, repository)?;
    Ok(Reply::Diagnostics {
        findings: doctor::diagnose(&facts),
        routing: facts.routing,
    })
}

pub(super) fn maintain(
    dir: &std::path::Path,
    repository: Option<&std::path::Path>,
) -> anyhow::Result<Reply> {
    Ok(Reply::Maintenance(doctor::maintain(
        dir,
        repository,
        &super::cli_executable()?,
    )?))
}
