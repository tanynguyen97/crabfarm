//! Settings sections and cache drafts that survive polling until the node reports their values.
use super::dialogs::{heading, note};
use super::view::{buttons, display_path, relative_time};
use super::{AccentChoice, Action, Block, Dashboard, Input, SettingsSection, ThemeChoice};
use crate::state::Confirmation;
use crabfarm::config::Config;
use crabfarm::settings::CacheSettings;

#[derive(Default)]
pub(super) struct CacheDraft {
    pub enabled: Option<bool>,
    pub retain: Option<bool>,
    pub worktrees: Option<bool>,
    pub results: Option<String>,
    pub inputs: Option<String>,
    pub age: Option<String>,
}

impl Dashboard {
    pub(super) fn remote_build_settings_changes(&self, saved: &Config) -> Option<bool> {
        self.remote_build_settings
            .filter(|&host| host != saved.remote_build)
    }

    fn unconfirmed_remote_build(snapshot: &crate::backend::Snapshot) -> bool {
        if let Some(local) = &snapshot.local {
            let active = crabfarm::status::ReportedSettings::from_status(local, &snapshot.counters);
            active.remote_build != Some(snapshot.settings.remote_build)
        } else {
            snapshot.running
        }
    }

    pub(super) fn remote_build_settings_to_apply(&self) -> Option<bool> {
        let snapshot = self.state.snapshot.as_ref()?;
        self.remote_build_settings_changes(&snapshot.settings)
            .or_else(|| {
                Self::unconfirmed_remote_build(snapshot).then_some(snapshot.settings.remote_build)
            })
    }

    fn compose_remote_build_settings(
        &self,
        blocks: &mut Vec<Block>,
        snapshot: &crate::backend::Snapshot,
    ) {
        let saved = &snapshot.settings;
        heading(blocks, "Remote Build coordinator");
        note(
            blocks,
            "Configure this machine only. Apply updates the running node immediately; a stopped node uses the saved values on next start. Active builds continue.",
        );
        if let Some(local) = &snapshot.local {
            let active = crabfarm::status::ReportedSettings::from_status(local, &snapshot.counters);
            let flag = match active.remote_build {
                Some(true) => "on",
                Some(false) => "off",
                None => "unknown",
            };
            note(blocks, format!("Active hosting: {flag}"));
        } else if !snapshot.running {
            note(
                blocks,
                "Node stopped. The saved setting takes effect on next start.",
            );
        }
        note(
            blocks,
            "Enable hosting only for trusted farm members. Their Cargo builds can run arbitrary build scripts as the node’s OS account.",
        );
        let host = self.remote_build_settings.unwrap_or(saved.remote_build);
        let enabled = !self.state.busy;
        note(
            blocks,
            "Hosting also permits retained workspaces, crates.io downloads and delegation to farm workers when the client workspace allows them and the coordinator meets their requirements.",
        );
        blocks.push(Block::CheckboxWithTooltip {
            label: "Host Remote Builds",
            checked: host,
            action: Action::HostRemoteBuild(!host),
            enabled,
            tooltip: "Accept whole Cargo commands from trusted farm members (remote_build). Turning off hosting lets the node clean up inactive retained workspaces.",
        });
        buttons(
            blocks,
            vec![(
                "Apply",
                Action::ApplyRemoteBuildSettings,
                enabled && self.remote_build_settings_to_apply().is_some(),
            )],
        );
        if Self::unconfirmed_remote_build(snapshot) {
            note(
                blocks,
                "The running node has not confirmed the saved coordinator settings yet. Check that the UI and node are up to date, then retry Apply.",
            );
        }
    }

    pub(super) fn cache_settings_values(&self) -> Option<CacheSettings> {
        let saved = &self.state.snapshot.as_ref()?.settings;
        let settings = CacheSettings {
            cache: self.cache_settings.enabled.unwrap_or(saved.cache),
            retain_blobs: self.cache_settings.retain.unwrap_or(saved.retain_blobs),
            cache_worktrees: self
                .cache_settings
                .worktrees
                .unwrap_or(saved.cache_worktrees),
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
            cache_max_age_days: self
                .cache_settings
                .age
                .as_ref()
                .map_or(Some(saved.cache_max_age_days), |value| {
                    value.trim().parse().ok()
                })?,
        };
        settings.validate().ok()?;
        Some(settings)
    }

    pub(super) fn cache_settings_changes(&self) -> Option<CacheSettings> {
        let saved = CacheSettings::from(&self.state.snapshot.as_ref()?.settings);
        self.cache_settings_values()
            .filter(|values| *values != saved)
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
        let cache = self.cache_settings.enabled.unwrap_or(config.cache);
        blocks.push(Block::Checkbox {
            label: "Compile cache",
            checked: cache,
            action: Action::CacheEnabled(!cache),
            enabled,
        });
        let retain = self.cache_settings.retain.unwrap_or(config.retain_blobs);
        blocks.push(Block::CheckboxWithTooltip {
            label: "Retain job inputs for reuse",
            checked: retain,
            action: Action::RetainBlobs(!retain),
            enabled,
            tooltip: "Retained inputs avoid uploads to peers. The peer still compiles the crate; its retention policy also applies.",
        });
        let worktrees = self
            .cache_settings
            .worktrees
            .unwrap_or(config.cache_worktrees);
        blocks.push(Block::Checkbox {
            label: "Share registry results across worktrees",
            checked: worktrees,
            action: Action::CacheWorktrees(!worktrees),
            enabled,
        });
        note(
            blocks,
            "On by default for eligible registry libraries on Windows x64 MSVC with Rust 1.100+. Stable paths can change what appears in compiler artifacts and debug information. Source locations stay unchanged. Proc macros, generated inputs and native libraries use exact-path caching. Local fallback uses the same path policy, including when the node is stopped. Rebuild Cargo-fresh artifacts to apply a changed policy.",
        );
        blocks.push(Block::Input(
            Input::CacheResultsLimit,
            "Compiled results limit (GB)",
        ));
        blocks.push(Block::Input(
            Input::CacheInputsLimit,
            "Job inputs limit (GB)",
        ));
        blocks.push(Block::Input(
            Input::CacheMaxAge,
            "Remove unused compiled results after (days)",
        ));
        blocks.push(Block::ButtonsWithTooltip(vec![(
            "Apply",
            Action::ApplyCacheSettings,
            enabled && self.cache_settings_changes().is_some(),
        )],
            "Apply updates the running node. Limits use whole GB; zero removes unused blobs. Age uses whole days; zero disables age cleanup. Cleanup runs about every 10 minutes.",
        ));
        note(
            blocks,
            "Turning retention off also disables result caching and removes unpinned job inputs. Turning only the compile cache off keeps existing results for later reuse. Use Clear cache to remove them.",
        );
        if snapshot.local.is_some()
            && snapshot.capabilities().cache_available != Some(true)
            && config.cache
            && config.retain_blobs
        {
            note(
                blocks,
                "Compile caching is configured on but unavailable. Check the node's farm cache key and storage folder.",
            );
        }
    }

    pub(super) fn compose_settings(&self, b: &mut Vec<Block>) {
        b.push(Block::SettingsNavigation);
        match self.settings_section {
            SettingsSection::Appearance => self.compose_appearance(b),
            SettingsSection::Builds => self.compose_builds(b),
            SettingsSection::MachineSetup => self.compose_machine_setup(b),
            SettingsSection::Cache => self.compose_cache(b),
            SettingsSection::Startup => self.compose_startup(b),
            SettingsSection::Updates => self.compose_updates(b),
        }
    }

    fn compose_updates(&self, b: &mut Vec<Block>) {
        heading(b, "Software updates");
        note(
            b,
            format!("Installed version: {}", env!("CARGO_PKG_VERSION")),
        );
        if self.updates.message() == "Congrats, you're up to date!" {
            b.push(Block::Badges(vec![super::Badge::Status(
                "Congrats, you're up to date!",
                super::view::machines::Tone::Success,
            )]));
        } else {
            note(b, self.updates.message());
        }
        note(
            b,
            format!(
                "Last checked: {}",
                self.updates
                    .last_checked()
                    .map_or_else(|| "Never".into(), relative_time),
            ),
        );
        buttons(
            b,
            vec![
                (
                    "Check for updates",
                    Action::CheckUpdate,
                    !self.updates.busy() && !self.updates.restart(),
                ),
                ("View releases and changelog", Action::OpenReleases, true),
            ],
        );
        note(b, "Release notes open in your browser.");
        if !self.updates.enabled() {
            note(
                b,
                "All builds can check for updates. Installing updates requires a complete stable build using the sign-in data home on a supported platform. Portable builds update in their current folder. Install updates manually for experimental and development builds.",
            );
            return;
        }
        note(
            b,
            "Stable releases are checked automatically. Installing an update stops the node after you confirm, then restarts the node and UI when the update finishes. Update all farm machines when protocol versions change.",
        );
        b.push(Block::Checkbox {
            label: "Automatically install when the node is stopped or idle for 5 minutes (this session)",
            checked: self.updates.auto_install(),
            action: Action::AutoInstallUpdate(!self.updates.auto_install()),
            enabled: !self.updates.installing() && !self.updates.restart(),
        });
        buttons(
            b,
            vec![(
                "Install update",
                Action::InstallUpdate,
                self.updates.can_install() && !self.state.busy && self.state.snapshot.is_some(),
            )],
        );
    }

    fn compose_appearance(&self, b: &mut Vec<Block>) {
        heading(b, "Appearance");
        note(b, "Theme");
        b.push(Block::ButtonsWithTooltip(
            vec![
                ("System", Action::Theme(ThemeChoice::System), true),
                ("Light", Action::Theme(ThemeChoice::Light), true),
                ("Dark", Action::Theme(ThemeChoice::Dark), true),
            ],
            "System follows your OS. Appearance changes apply immediately and are saved for next time.",
        ));
        note(b, "Main color");
        for choices in AccentChoice::ALL.chunks(4) {
            b.push(Block::ButtonsWithTooltip(
                choices
                    .iter()
                    .copied()
                    .map(|choice| (choice.label(), Action::Accent(choice), true))
                    .collect(),
                "Orange is the default. Changes apply immediately and are saved for next time.",
            ));
        }
        #[cfg(windows)]
        {
            heading(b, "Window behavior");
            b.push(Block::CheckboxWithTooltip {
                label: "Minimize to tray",
                checked: self.state.minimize_to_tray,
                action: Action::MinimizeToTray(!self.state.minimize_to_tray),
                enabled: true,
                tooltip: "Off by default. When enabled, minimizing hides the window to the tray. Changes apply immediately and are saved for next time.",
            });
        }
    }

    fn compose_builds(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
        heading(b, "Node capacity");
        if let Some(snapshot) = &s.snapshot {
            note(
                b,
                format!(
                    "Serving slots: {} · Local slots: {} · Accept remote jobs: {}",
                    snapshot.settings.slots,
                    snapshot.settings.local_slots,
                    snapshot.settings.accept_remote_jobs
                ),
            );
            b.push(Block::CapacityInputs);
            let accepting = self
                .accepting
                .unwrap_or(snapshot.settings.accept_remote_jobs);
            b.push(Block::Checkbox {
                label: "Accept remote jobs",
                checked: accepting,
                action: Action::AcceptRemote(!accepting),
                enabled,
            });
            b.push(Block::ButtonsWithTooltip(
                vec![(
                    "Apply",
                    Action::ApplyCapacity,
                    enabled && self.capacity_changes().is_some(),
                )],
                "Apply updates the running node immediately. Active jobs finish normally; lower limits delay new starts. Serving slots: 0 to 128. Local slots: 1 to 128.",
            ));
            heading(b, "Build placement (rustc wrapper)");
            note(
                b,
                format!("Placement mode: {:?}", snapshot.settings.build_mode()),
            );
            note(
                b,
                "These modes place eligible compiler jobs from the rustc wrapper; they do not route whole Cargo commands. Choose a repository’s Cargo route and Remote Build coordinator under Repositories.",
            );
            use crabfarm::config::BuildMode;
            b.push(Block::ButtonsWithTooltip(
                vec![
                    (
                        "Automatic",
                        Action::BuildMode(BuildMode::Automatic),
                        enabled,
                    ),
                    (
                        "Prefer remote",
                        Action::BuildMode(BuildMode::PreferRemote),
                        enabled,
                    ),
                    (
                        "Prefer local",
                        Action::BuildMode(BuildMode::PreferLocal),
                        enabled,
                    ),
                    ("Adaptive", Action::BuildMode(BuildMode::Adaptive), enabled),
                ],
                "Automatic compares free slots and upload cost; ties go local. Prefer remote uses eligible peers. Prefer local fills local slots then spills to peers. Adaptive prefers peers and gates local starts on CPU/RAM headroom. Selecting a mode saves it and applies it immediately. Active builds continue.",
            ));
            heading(b, "Proc-macro inputs");
            use crabfarm::config::ProcMacroPolicy;
            note(
                b,
                format!("Input policy: {:?}", snapshot.settings.proc_macro_policy),
            );
            b.push(Block::ButtonsWithTooltip(
                vec![
                    (
                        "Sandbox",
                        Action::ProcMacroPolicy(ProcMacroPolicy::Sandbox),
                        enabled,
                    ),
                    (
                        "Strict",
                        Action::ProcMacroPolicy(ProcMacroPolicy::Strict),
                        enabled,
                    ),
                ],
                "Sandbox permits remote proc-macro consumers, but optional external file reads may escape input tracking. Strict keeps these consumers local and bypasses crabfarm result reuse, reducing remote coverage. Selecting a policy saves it and applies it to new jobs. Active jobs keep their input policy. A stopped node uses it on next start. Cargo freshness and the inner compiler cache still apply.",
            ));
            self.compose_remote_build_settings(b, snapshot);
        } else {
            note(
                b,
                "Farm status unavailable; capacity and scheduling are not shown.",
            );
        }
    }

    fn compose_startup(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
        heading(b, "Startup at sign-in");
        if let Some(snapshot) = &s.snapshot {
            match snapshot.autostart {
                Ok(on) => b.push(Block::Checkbox {
                    label: "Startup at sign-in",
                    checked: on,
                    action: Action::Confirm(Confirmation::Startup(!on)),
                    enabled,
                }),
                Err(reason) => note(b, reason.message()),
            }
        } else {
            note(
                b,
                "Farm status unavailable; startup controls are not shown.",
            );
        }
        note(b, "Quitting this app leaves the node running.");
    }

    fn compose_cache(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let enabled = !s.busy;
        self.compose_cache_settings(b);
        heading(b, "Local storage");
        note(
            b,
            s.snapshot.as_ref().map_or_else(
                || "Storage folder: unavailable".into(),
                |snapshot| format!("Storage folder: {}", display_path(&snapshot.cache_path)),
            ),
        );
        note(
            b,
            s.cache.map_or_else(
                || "Not measured".into(),
                |u| {
                    format!(
                        "{:.2} GB · {} cached results",
                        u.bytes as f64 / 1_073_741_824.,
                        u.entries
                    )
                },
            ),
        );
        buttons(
            b,
            vec![
                ("Open cache folder", Action::OpenCache, enabled),
                ("Change cache folder…", Action::ChangeCache, enabled),
            ],
        );
        b.push(Block::ButtonsWithTooltip(
            vec![(
                "Clear cache…",
                Action::Confirm(Confirmation::ClearCache),
                enabled,
            )],
            "Removes results on this machine only. Future builds repopulate it. Usage refreshes automatically while this page is open.",
        ));
        heading(b, "Input reuse");
        if s.snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.local.is_some())
        {
            let line = crabfarm::status::input_reuse_line(&s.snapshot.as_ref().unwrap().counters);
            if let Some((reuse, requested)) = line.trim().split_once("; ") {
                note(b, reuse);
                b.push(Block::NoteWithTooltip(
                        requested.to_string(),
                        "Unique input data requested by peers for remote compilation attempts that started, measured before compression. This is not network traffic.",
                    ));
            } else {
                note(b, line.trim());
            }
        } else {
            note(b, "Input reuse: unavailable while the node is stopped.");
        }
        note(
            b,
            "Input sizes are uncompressed; network traffic is measured separately.",
        );
        if let Some(line) = s
            .snapshot
            .as_ref()
            .and_then(|snapshot| crabfarm::status::proc_macro_policy_line(&snapshot.counters))
        {
            note(b, line);
        }
        heading(b, "Compiled-result reuse");
        note(
            b,
            format!(
                "Hits since node restart: {}",
                if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
                    (s.counter("cache_hit_local") + s.counter("cache_hit_farm")).to_string()
                } else {
                    "—".into()
                }
            ),
        );
        note(
            b,
            "A miss is normal when compiler, inputs, arguments or paths change. Exact-path caching requires matching working, source, dependency and output paths. Cargo-fresh builds do not invoke crabfarm or add hits.",
        );
        if let Some(snapshot) = &s.snapshot
            && snapshot.local.is_some()
        {
            note(
                b,
                format!(
                    "Local hits: {} · Farm hits: {} · Misses: {} · Output restored: {:.2} MiB",
                    s.counter("cache_hit_local"),
                    s.counter("cache_hit_farm"),
                    s.counter("cache_miss"),
                    s.counter("cache_bytes_saved") as f64 / 1_048_576.
                ),
            );
        }
    }
}
