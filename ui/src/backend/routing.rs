use super::Reply;
use std::path::Path;

pub(super) fn enable(dir: &Path, path: &Path, enabled: bool) -> anyhow::Result<Reply> {
    crabfarm::route::set_enabled(dir, path, enabled).map_err(route_error)?;
    crabfarm::repositories::remember(dir, path)?;
    Ok(Reply::Route(crabfarm::route::status(dir, path)))
}

pub(super) fn route_error(error: anyhow::Error) -> anyhow::Error {
    if error.is::<crabfarm::route::LegacyRouteBlocked>() {
        anyhow::anyhow!("Wrapper routing unavailable. Check with `crabfarm route status`.")
    } else {
        error
    }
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
        match crabfarm::route::uninstall(dir) {
            Ok(message) => message,
            Err(error) if error.is::<crabfarm::route::LegacyRouteBlocked>() => {
                return Ok(Reply::RouteDispatcherBlocked(
                    "The Cargo dispatcher is still required by a saved repository route. Check your registrations with `crabfarm route list`.".into(),
                ));
            }
            Err(error) => return Err(error),
        }
    };
    Ok(Reply::RouteMessage(message))
}
