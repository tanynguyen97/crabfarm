//! Cache settings drafts survive polling until the node reports their values.
use super::dialogs::{heading, note};
use super::{Action, Block, Dashboard, Input};
use crabfarm::settings::CacheSettings;

#[derive(Default)]
pub(super) struct CacheDraft {
    pub enabled: Option<bool>,
    pub retain: Option<bool>,
    pub results: Option<String>,
    pub inputs: Option<String>,
}

impl Dashboard {
    pub(super) fn cache_settings_values(&self) -> Option<CacheSettings> {
        let saved = &self.state.snapshot.as_ref()?.settings;
        let settings = CacheSettings {
            cache: self.cache_settings.enabled.unwrap_or(saved.cache),
            retain_blobs: self.cache_settings.retain.unwrap_or(saved.retain_blobs),
            cache_entries_max_gb: self
                .cache_settings
                .results
                .as_ref()
                .map_or(Some(saved.cache_entries_max_gb), |value| {
                    value.trim().parse().ok()
                })?,
            cache_max_gb: self
                .cache_settings
                .inputs
                .as_ref()
                .map_or(Some(saved.cache_max_gb), |value| value.trim().parse().ok())?,
        };
        settings.validate().ok()?;
        Some(settings)
    }

    pub(super) fn compose_cache_settings(&self, blocks: &mut Vec<Block>) {
        heading(blocks, "Cache settings");
        let Some(snapshot) = &self.state.snapshot else {
            note(
                blocks,
                "Cache settings unavailable. Refresh node status and retry.",
            );
            return;
        };
        let enabled = !self.state.busy;
        let config = &snapshot.settings;
        note(
            blocks,
            format!(
                "Compile cache: {} · Retain job inputs: {}",
                if config.cache { "on" } else { "off" },
                if config.retain_blobs { "yes" } else { "no" }
            ),
        );
        note(blocks, "Compile cache");
        blocks.push(Block::Buttons(vec![
            ("On", Action::CacheEnabled(true), enabled),
            ("Off", Action::CacheEnabled(false), enabled),
        ]));
        note(blocks, "Retain job inputs for reuse");
        blocks.push(Block::Buttons(vec![
            ("Yes", Action::RetainBlobs(true), enabled),
            ("No", Action::RetainBlobs(false), enabled),
        ]));
        blocks.push(Block::Input(
            Input::CacheResultsLimit,
            "Compiled results limit (GB)",
        ));
        blocks.push(Block::Input(
            Input::CacheInputsLimit,
            "Job inputs limit (GB)",
        ));
        blocks.push(Block::Buttons(vec![(
            "Apply",
            Action::ApplyCacheSettings,
            enabled && self.cache_settings_values().is_some(),
        )]));
        note(
            blocks,
            "Apply saves and updates the running node. Limits use whole GB (1,073,741,824 bytes); zero removes unused blobs during cleanup. Active builds keep the inputs they need.",
        );
        note(
            blocks,
            "Turning retention off also disables result caching and removes unpinned job inputs. Turning only the compile cache off keeps existing results for later reuse. Use Clear cache to remove them.",
        );
        if snapshot.local.is_some()
            && snapshot.counter("cache_enabled") == 0
            && config.cache
            && config.retain_blobs
        {
            note(
                blocks,
                "Compile caching is configured on but unavailable. Check the node's farm cache key and storage folder.",
            );
        }
    }
}
