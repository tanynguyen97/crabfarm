use super::Reply;
use crabfarm::doctor;

pub(super) fn gather(
    dir: &std::path::Path,
    repository: Option<&std::path::Path>,
) -> anyhow::Result<Reply> {
    let facts = doctor::gather_for_project(dir, repository)?;
    if let Some(path) = repository.filter(|path| crabfarm::route::common_dir(path).is_some()) {
        crabfarm::repositories::remember(dir, path)?;
    }
    Ok(Reply::Diagnostics {
        findings: doctor::diagnose(&facts),
        routing: facts.routing,
    })
}

pub(super) fn maintain(
    dir: &std::path::Path,
    repository: Option<&std::path::Path>,
) -> anyhow::Result<Reply> {
    let result = doctor::maintain(dir, repository, &super::cli_executable()?)?;
    if !result.blocked
        && let Some(path) = repository.filter(|path| crabfarm::route::common_dir(path).is_some())
    {
        crabfarm::repositories::remember(dir, path)?;
    }
    Ok(Reply::Maintenance(result))
}
