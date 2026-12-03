//! Persistence and ownership of automatically installed toolchains.

use super::Installed;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(super) const AUTO_FILE: &str = "auto-toolchains.toml";

/// Names present in `after` but not in `before`: what one install added.
pub(super) fn newly_added(before: &[String], after: &[Installed]) -> Vec<String> {
    after
        .iter()
        .filter(|t| !before.contains(&t.name))
        .map(|t| t.name.clone())
        .collect()
}

pub(super) fn load_auto(data_dir: &Path, installed: &[Installed]) -> Vec<String> {
    #[derive(Deserialize, Default)]
    struct F {
        #[serde(default)]
        names: Vec<String>,
    }
    let f: F = std::fs::read_to_string(data_dir.join(AUTO_FILE))
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default();
    f.names
        .into_iter()
        .filter(|n| installed.iter().any(|t| t.name == *n))
        .collect()
}

pub(super) fn write_auto(data_dir: &Path, names: &[String]) -> anyhow::Result<()> {
    #[derive(Serialize)]
    struct F<'a> {
        names: &'a [String],
    }
    let text = toml::to_string(&F { names }).context("encode auto toolchains")?;
    std::fs::create_dir_all(data_dir).context("create data dir")?;
    let tmp = data_dir.join(format!("{AUTO_FILE}.tmp"));
    std::fs::write(&tmp, text).context("write auto toolchains")?;
    std::fs::rename(&tmp, data_dir.join(AUTO_FILE)).context("replace auto toolchains")
}

#[cfg(test)]
mod tests;
