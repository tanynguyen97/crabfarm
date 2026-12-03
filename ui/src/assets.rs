//! Icons the dashboard draws that Kit's default bundle does not embed.
use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

// `activity` and `route` match the Activity and Cargo routing tabs but are not
// among Kit's default component icons, so the app embeds them itself.
icon_assets!(ExtraIcons, [Activity, Route]);

/// The application's asset source: the extra tab icons first, then Kit's
/// default component bundle. A path neither source embeds stays an error, so a
/// missing icon is reported instead of silently drawing blank.
pub(crate) struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests;
