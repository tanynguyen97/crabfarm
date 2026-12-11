use super::Reply;
use std::path::Path;

pub(super) fn enable(dir: &Path, path: &Path, enabled: bool) -> anyhow::Result<Reply> {
    crabfarm::route::set_enabled(dir, path, enabled)?;
    crabfarm::repositories::remember(dir, path)?;
    Ok(Reply::Route(crabfarm::route::status(dir, path)))
}

pub(super) fn install(dir: &Path, enabled: bool) -> anyhow::Result<Reply> {
    let message = if enabled {
        let cli = super::cli_executable()?;
        crabfarm::route::install(dir, &cli)?
    } else {
        crabfarm::route::uninstall(dir)?
    };
    Ok(Reply::RouteMessage(message))
}
