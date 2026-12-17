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
        match crabfarm::route::install(dir, &cli) {
            Ok(message) => message,
            Err(error) if error.is::<crabfarm::route::DispatcherReplaceBlocked>() => {
                return Ok(Reply::RouteDispatcherBlocked(error.to_string()));
            }
            Err(error) => return Err(error),
        }
    } else {
        crabfarm::route::uninstall(dir)?
    };
    Ok(Reply::RouteMessage(message))
}
