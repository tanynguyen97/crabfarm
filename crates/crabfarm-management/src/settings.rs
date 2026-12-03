//! Local node settings shared by administration clients.
use std::path::Path;

/// Persist the scheduling preference; the node reads it on its next start.
pub fn set_prefer_remote(dir: &Path, enabled: bool) -> anyhow::Result<()> {
    set_build_mode(dir, enabled.into())
}

/// Save a mode without restarting the node, preserving unrelated TOML and comments.
/// Synchronize the legacy switch so older binaries retain the closest behavior.
pub fn set_build_mode(dir: &Path, mode: crate::config::BuildMode) -> anyhow::Result<()> {
    let path = dir.join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    // Validate known fields too: syntactically valid TOML may not be a Config.
    let config: crate::config::Config = toml::from_str(&text)?;
    config.validate()?;
    let mut document: toml_edit::DocumentMut = text.parse()?;
    let mut value = toml_edit::Value::from(mode == crate::config::BuildMode::PreferRemote);
    if let Some(previous) = document
        .get("prefer_remote")
        .and_then(|item| item.as_value())
    {
        *value.decor_mut() = previous.decor().clone();
    }
    document["prefer_remote"] = toml_edit::Item::Value(value);
    let mut value = toml_edit::Value::from(match mode {
        crate::config::BuildMode::Automatic => "automatic",
        crate::config::BuildMode::PreferRemote => "prefer_remote",
        crate::config::BuildMode::PreferLocal => "prefer_local",
        crate::config::BuildMode::Adaptive => "adaptive",
    });
    if let Some(previous) = document.get("build_mode").and_then(|item| item.as_value()) {
        *value.decor_mut() = previous.decor().clone();
    }
    document["build_mode"] = toml_edit::Item::Value(value);
    crate::secfile::write_private(&path, document.to_string().as_bytes())
}

#[cfg(test)]
mod tests;
