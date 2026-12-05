//! Page metadata composition and selectable-text preservation.

use super::super::dialogs::{heading, note};
use super::super::{AccentChoice, Action, Block, Dashboard, Input, Tab, ThemeChoice};
use crate::state::Confirmation;
use iced::widget::text_editor;

pub(super) fn buttons(b: &mut Vec<Block>, actions: Vec<(&'static str, Action, bool)>) {
    b.push(Block::Buttons(actions));
}

impl Dashboard {
    pub(in crate::dashboard) fn rebuild(&mut self) {
        self.rebuild_page();
        self.rebuild_dialog();
        if self.status.text() != self.state.message {
            self.status = text_editor::Content::with_text(&self.state.message);
        }
    }

    /// Recompose only the main page. Dialog input does not need to pay this cost.
    pub(in crate::dashboard) fn rebuild_page(&mut self) {
        let mut blocks = self.compose_page();
        // Keep cursor/selection while unchanged metadata is refreshed.
        preserve_text(&mut blocks, &mut self.blocks);
        self.blocks = blocks;
    }

    /// Recompose only the dialog. Main-page input does not need to diff it.
    pub(in crate::dashboard) fn rebuild_dialog(&mut self) {
        let mut dialog = self.compose_dialog();
        preserve_text(&mut dialog, &mut self.dialog_blocks);
        self.dialog_blocks = dialog;
    }

    fn compose_page(&self) -> Vec<Block> {
        let s = &self.state;
        let enabled = !s.busy;
        let mut b = vec![];
        heading(&mut b, s.tab.title());
        match s.tab {
            Tab::Overview => {
                let overview = s.overview();
                let live = s.snapshot.as_ref().is_some_and(|s| s.local.is_some());
                heading(
                    &mut b,
                    if s.snapshot.is_none() {
                        "Farm status unavailable"
                    } else if s.snapshot.as_ref().is_some_and(|s| !s.in_farm) {
                        "Create or join your farm"
                    } else if !live {
                        "Your node is not connected"
                    } else if overview.ready {
                        "Your farm is ready"
                    } else {
                        "Waiting for remote capacity"
                    },
                );
                note(
                    &mut b,
                    if live {
                        format!(
                            "{} connected · {} remote slots available",
                            overview.connected, overview.slots
                        )
                    } else if s.snapshot.is_none() {
                        "Farm status is unavailable. Check Cargo routing or reopen this app.".into()
                    } else if s.snapshot.as_ref().is_some_and(|s| !s.in_farm) {
                        "Set up a farm before starting the node.".into()
                    } else {
                        "Start the node or check Cargo routing.".into()
                    },
                );
                let mut actions = vec![("View machines", Action::Tab(Tab::Machines), true)];
                if overview.connected == 0 {
                    actions.push(("Invite machines", Action::Invite, enabled));
                }
                buttons(&mut b, actions);
                b.push(Block::Chart);
                if overview.attention {
                    buttons(
                        &mut b,
                        vec![(
                            "A connection needs attention: check setup",
                            Action::Tab(Tab::Projects),
                            true,
                        )],
                    );
                }
            }
            Tab::Machines => {
                buttons(&mut b, vec![("Invite machines", Action::Invite, enabled)]);
                if let Some(snapshot) = &s.snapshot {
                    if let Some(local) = &snapshot.local {
                        heading(&mut b, &format!("{} · this machine", local.node_name));
                        note(
                            &mut b,
                            format!(
                                "{} · Serving: {}/{} busy · Local compiles: {}/{}",
                                local.host_triple,
                                local.slots_busy,
                                local.slots_total,
                                s.counter("running_local"),
                                s.counter("local_slots")
                            ),
                        );
                    }
                    for (info, status) in &snapshot.peers {
                        heading(&mut b, &info.node_name);
                        if let Some(status) = status {
                            let peer = snapshot.peer(info, Some(status));
                            note(
                                &mut b,
                                format!(
                                    "{} · {}/{} slots busy · {}",
                                    status.host_triple,
                                    status.slots_busy,
                                    status.slots_total,
                                    if peer.failing {
                                        "Job connections failing"
                                    } else if !peer.compatible {
                                        "Compatibility limited in the Windows-first release"
                                    } else if !peer.accepting {
                                        "Not accepting work"
                                    } else {
                                        "Connected"
                                    }
                                ),
                            );
                            let expanded = self.expanded.contains(&info.node_id);
                            buttons(
                                &mut b,
                                vec![(
                                    if expanded {
                                        "Hide details"
                                    } else {
                                        "Connection & toolchains"
                                    },
                                    Action::PeerDetails(info.node_id),
                                    true,
                                )],
                            );
                            if expanded {
                                note(
                                    &mut b,
                                    format!(
                                        "Job connection: {:?}",
                                        crabfarm::node::Reach::from_code(
                                            snapshot.counter(&format!(
                                                "reach.{}",
                                                info.node_id.to_hex()
                                            ))
                                        )
                                    ),
                                );
                                for (i, tc) in status.toolchains.iter().enumerate() {
                                    note(
                                        &mut b,
                                        format!(
                                            "{} · {}",
                                            tc.release,
                                            tc.commit_hash.chars().take(12).collect::<String>()
                                        ),
                                    );
                                    if let Some(targets) = status.targets.get(i) {
                                        note(&mut b, targets.join("\n"));
                                    }
                                }
                                if status.toolchains.is_empty() {
                                    note(&mut b, "No toolchains reported.");
                                }
                            }
                        } else {
                            note(
                                &mut b,
                                format!("Offline · last seen {} UTC", utc(info.last_seen)),
                            );
                        }
                    }
                    if snapshot.peers.is_empty() {
                        note(
                            &mut b,
                            "No remote machines yet. Invite a trusted machine to add capacity.",
                        );
                    }
                    if snapshot.in_farm {
                        buttons(
                            &mut b,
                            vec![("Join another farm…", Action::JoinFarm, enabled)],
                        );
                        note(
                            &mut b,
                            "The node must be stopped first. The old identity is backed up under left-farms.",
                        );
                    }
                } else {
                    note(&mut b, "No live machine status available.");
                }
                note(
                    &mut b,
                    "Only connect machines you own and trust. Members execute each other's build-time code.",
                );
            }
            Tab::Projects => self.compose_projects(&mut b),
            Tab::Cache => {
                self.compose_cache_settings(&mut b);
                heading(&mut b, "Local storage");
                note(
                    &mut b,
                    s.snapshot.as_ref().map_or_else(
                        || "Storage folder: unavailable".into(),
                        |snapshot| {
                            format!("Storage folder: {}", display_path(&snapshot.cache_path))
                        },
                    ),
                );
                note(
                    &mut b,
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
                    &mut b,
                    vec![
                        ("Open cache folder", Action::OpenCache, enabled),
                        ("Change cache folder…", Action::ChangeCache, enabled),
                    ],
                );
                note(
                    &mut b,
                    "Usage refreshes automatically while this page is open.",
                );
                heading(&mut b, "Result reuse");
                note(
                    &mut b,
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
                    &mut b,
                    "A miss is normal when compiler, inputs, arguments or paths change.",
                );
                heading(&mut b, "Clear local cache");
                note(
                    &mut b,
                    "Removes results on this machine only. Future builds repopulate it.",
                );
                buttons(
                    &mut b,
                    vec![(
                        "Clear cache…",
                        Action::Confirm(Confirmation::ClearCache),
                        enabled,
                    )],
                );
            }
            Tab::Settings => {
                heading(&mut b, "Appearance");
                note(&mut b, "Theme");
                buttons(
                    &mut b,
                    vec![
                        ("System", Action::Theme(ThemeChoice::System), true),
                        ("Light", Action::Theme(ThemeChoice::Light), true),
                        ("Dark", Action::Theme(ThemeChoice::Dark), true),
                    ],
                );
                note(
                    &mut b,
                    "System follows your OS. Appearance changes apply immediately and are saved for next time.",
                );
                note(&mut b, "Main color");
                buttons(
                    &mut b,
                    AccentChoice::ALL
                        .into_iter()
                        .map(|choice| (choice.label(), Action::Accent(choice), true))
                        .collect(),
                );
                note(&mut b, "Orange is the default.");
                #[cfg(windows)]
                {
                    heading(&mut b, "Window behavior");
                    b.push(Block::MinimizeToTray(s.minimize_to_tray));
                    note(
                        &mut b,
                        "Off by default. When enabled, minimizing hides the window to the tray. Changes apply immediately and are saved for next time.",
                    );
                }
                heading(&mut b, "Node capacity");
                if let Some(snapshot) = &s.snapshot {
                    note(
                        &mut b,
                        format!(
                            "Serving slots: {} · Local slots: {} · Accept remote jobs: {}",
                            snapshot.settings.slots,
                            snapshot.settings.local_slots,
                            snapshot.settings.accept_remote_jobs
                        ),
                    );
                    b.push(Block::Input(Input::ServingSlots, "Serving slots"));
                    b.push(Block::Input(Input::LocalSlots, "Local slots"));
                    note(&mut b, "Accept remote jobs");
                    buttons(
                        &mut b,
                        vec![
                            ("Yes", Action::AcceptRemote(true), enabled),
                            ("No", Action::AcceptRemote(false), enabled),
                            (
                                "Apply",
                                Action::ApplyCapacity,
                                enabled && self.capacity_values().is_some(),
                            ),
                        ],
                    );
                    note(
                        &mut b,
                        "Apply updates the running node immediately. Active jobs finish normally; lower limits delay new starts. Serving slots: 0 to 128. Local slots: 1 to 128.",
                    );
                    heading(&mut b, "Build scheduling");
                    note(
                        &mut b,
                        format!("Build mode: {:?}", snapshot.settings.build_mode()),
                    );
                    use crabfarm::config::BuildMode;
                    buttons(
                        &mut b,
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
                    );
                    note(
                        &mut b,
                        "Automatic compares free slots and upload cost; ties go local. Prefer remote uses eligible peers. Prefer local fills local slots then spills to peers. Adaptive prefers peers and gates local starts on CPU/RAM headroom.",
                    );
                    note(
                        &mut b,
                        "Selecting a mode saves it and applies it immediately. Active builds continue.",
                    );
                    heading(&mut b, "Startup at sign-in");
                    match snapshot.autostart {
                        Some(on) => {
                            note(&mut b, if on { "Enabled" } else { "Disabled" });
                            buttons(
                                &mut b,
                                vec![(
                                    if on {
                                        "Disable startup…"
                                    } else {
                                        "Enable startup…"
                                    },
                                    Action::Confirm(Confirmation::Startup(!on)),
                                    enabled,
                                )],
                            );
                        }
                        None => note(&mut b, "Unavailable for this data home"),
                    }
                } else {
                    note(
                        &mut b,
                        "Farm status unavailable; capacity, scheduling and startup are not shown.",
                    );
                }
                heading(&mut b, "Cache");
                buttons(
                    &mut b,
                    vec![("Configure cache", Action::Tab(Tab::Cache), true)],
                );
                heading(&mut b, "Cargo integration");
                buttons(
                    &mut b,
                    vec![("Set up Cargo routing", Action::Tab(Tab::Projects), true)],
                );
                note(&mut b, "Quitting this app leaves the node running.");
            }
            Tab::Activity => self.compose_activity(&mut b),
        }
        b
    }
}

fn preserve_text(new: &mut [Block], old: &mut [Block]) {
    for (new, old) in new.iter_mut().zip(old) {
        match (new, old) {
            (Block::Text { content: a, .. }, Block::Text { content: b, .. })
                if a.text() == b.text() =>
            {
                std::mem::swap(a, b)
            }
            (Block::JobRow(a), Block::JobRow(b)) => {
                for (a, b) in a.iter_mut().zip(b) {
                    if a.text() == b.text() {
                        std::mem::swap(a, b);
                    }
                }
            }
            _ => {}
        }
    }
}
pub(super) fn utc(seconds: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp(seconds as i64)
        .map(|d| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                d.year(),
                d.month() as u8,
                d.day(),
                d.hour(),
                d.minute(),
                d.second()
            )
        })
        .unwrap_or_else(|_| "Unknown time".into())
}

/// Keep Windows canonical paths readable while retaining their absolute location.
pub(in crate::dashboard) fn display_path(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    if cfg!(windows) {
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        if let Some(local) = text.strip_prefix(r"\\?\") {
            return local.into();
        }
    }
    text
}
