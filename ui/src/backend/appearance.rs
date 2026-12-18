//! Companion-only preferences, separate from node configuration.
use crate::model::{AccentChoice, Appearance, ThemeChoice};
use std::path::Path;

pub(super) fn load(dir: &Path) -> Appearance {
    std::fs::read_to_string(dir.join("ui-appearance.conf"))
        .map(|text| decode(&text))
        .unwrap_or_default()
}

fn decode(text: &str) -> Appearance {
    let mut value = Appearance::default();
    for line in text.lines() {
        if let Some(theme) = line.strip_prefix("theme=") {
            value.theme = match theme {
                "light" => ThemeChoice::Light,
                "dark" => ThemeChoice::Dark,
                _ => ThemeChoice::System,
            };
        }
        if let Some(enabled) = line.strip_prefix("minimize_to_tray=") {
            value.minimize_to_tray = enabled == "true";
        }
        if let Some(enabled) = line.strip_prefix("auto_install_updates=") {
            value.auto_install_updates = enabled == "true";
        }
        if let Some(accent) = line.strip_prefix("accent=") {
            value.accent = AccentChoice::ALL
                .into_iter()
                .find(|choice| choice.label().eq_ignore_ascii_case(accent))
                .unwrap_or_default();
        }
    }
    value
}

pub(super) fn save(dir: &Path, value: Appearance) -> anyhow::Result<()> {
    let theme = match value.theme {
        ThemeChoice::System => "system",
        ThemeChoice::Light => "light",
        ThemeChoice::Dark => "dark",
    };
    crabfarm::secfile::write_private(
        &dir.join("ui-appearance.conf"),
        format!(
            "theme={theme}\naccent={}\nminimize_to_tray={}\nauto_install_updates={}\n",
            value.accent.label(),
            value.minimize_to_tray,
            value.auto_install_updates
        )
        .as_bytes(),
    )
}

#[cfg(test)]
mod tests;
