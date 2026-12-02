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
    let _: crate::config::Config = toml::from_str(&text)?;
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
    });
    if let Some(previous) = document.get("build_mode").and_then(|item| item.as_value()) {
        *value.decor_mut() = previous.decor().clone();
    }
    document["build_mode"] = toml_edit::Item::Value(value);
    crate::secfile::write_private(&path, document.to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn all_three_modes_round_trip_and_override_legacy_remote_preference() {
        use crate::config::BuildMode;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), "prefer_remote = true\n").unwrap();
        for mode in [
            BuildMode::PreferLocal,
            BuildMode::PreferRemote,
            BuildMode::Automatic,
        ] {
            set_build_mode(dir.path(), mode).unwrap();
            let config = Config::load(dir.path()).unwrap();
            assert_eq!(config.build_mode(), mode);
            assert_eq!(config.prefer_remote, mode == BuildMode::PreferRemote);
        }
    }

    #[test]
    fn scheduling_preference_is_saved_both_ways_without_changing_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "# capacity\nlocal_slots = 3\nprefer_remote = false # scheduling\nfuture_setting = 'keep'\n").unwrap();
        for enabled in [true, false] {
            set_prefer_remote(dir.path(), enabled).unwrap();
            let config = Config::load(dir.path()).unwrap();
            assert_eq!(config.prefer_remote, enabled);
            assert_eq!(config.local_slots, 3);
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains("# capacity"));
            assert!(text.contains("# scheduling"));
            assert!(text.contains("future_setting = 'keep'"));
        }
    }

    #[test]
    fn missing_config_is_created_and_invalid_config_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        set_prefer_remote(dir.path(), true).unwrap();
        assert!(Config::load(dir.path()).unwrap().prefer_remote);
        let path = dir.path().join("config.toml");
        for text in ["broken = [", "local_slots = 'invalid'"] {
            std::fs::write(&path, text).unwrap();
            assert!(set_prefer_remote(dir.path(), false).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}
