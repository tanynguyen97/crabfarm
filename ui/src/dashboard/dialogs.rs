use super::*;

impl Dashboard {
    pub(super) fn open_dialog(&mut self, dialog: Dialog) -> Task<Message> {
        if let Dialog::Confirm(Confirmation::RepositoryTest(index, _)) = dialog {
            let Some(repository) = self
                .state
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.repositories.get(index))
                .filter(|repository| repository.coordinator.is_none())
            else {
                return Task::none();
            };
            self.project = view::display_path(&repository.path);
            self.state.select_repository(self.selected_repository());
        }
        if matches!(dialog, Dialog::Setup | Dialog::JoinFarm) {
            self.code.zeroize();
            self.code_generation += 1;
        }
        if matches!(dialog, Dialog::ChangeCache) {
            self.cache_destination.clear();
            self.cache_mode = crabfarm::cache_admin::ChangeMode::Migrate;
        }
        self.state.dialog = Some(dialog);
        match dialog {
            Dialog::Setup | Dialog::JoinFarm => {
                iced::widget::operation::focus(iced::widget::Id::new("machine-name"))
            }
            Dialog::ChangeCache => {
                iced::widget::operation::focus(iced::widget::Id::new("cache-path"))
            }
            Dialog::Invite => {
                self.address = self
                    .state
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.invite_addresses.first())
                    .cloned()
                    .unwrap_or_default();
                iced::widget::operation::focus(iced::widget::Id::new("invite-address"))
            }
            _ => iced::widget::operation::focus(iced::widget::Id::unique()),
        }
    }
    pub(super) fn close_dialog(&mut self) {
        self.code.zeroize();
        self.code_generation += 1;
        self.cache_destination.clear();
        self.state.close_dialog();
    }
    pub(super) fn submit_dialog(&mut self) -> bool {
        if self.state.busy {
            return false;
        }
        if matches!(
            self.state.dialog,
            Some(Dialog::Confirm(Confirmation::InstallUpdate))
        ) {
            self.close_dialog();
            self.updates.install(true);
            return true;
        }
        if matches!(self.state.dialog, Some(Dialog::ChangeCache)) {
            if self.state.snapshot.as_ref().is_none_or(|s| s.running) {
                return false;
            }
            let destination = std::path::Path::new(self.cache_destination.trim());
            if !destination.is_absolute() {
                self.state.set_error_message(
                    "Choose an empty folder using Browse or enter its absolute path.",
                    std::time::Instant::now(),
                );
                return false;
            }
            self.cache_destination = self.cache_destination.trim().to_string();
            self.state.dialog = Some(Dialog::ChangeCacheConfirm);
            return true;
        }
        if matches!(self.state.dialog, Some(Dialog::JoinFarm)) {
            if crabfarm::farm::validate_node_name(self.name.trim()).is_err()
                || crabfarm::farm::JoinCode::parse(self.code.trim()).is_err()
            {
                self.state.set_error_message(
                    "Enter a valid machine name and join code.",
                    std::time::Instant::now(),
                );
                return false;
            }
            if self.state.snapshot.as_ref().is_none_or(|s| s.running) {
                return false;
            }
            self.state.dialog = Some(Dialog::JoinFarmConfirm);
            return true;
        }
        let request = match self.state.dialog {
            Some(Dialog::Setup) => Request::Setup {
                name: self.name.trim().into(),
                code: Zeroizing::new(self.code.to_string()),
            },
            Some(Dialog::JoinFarmConfirm)
                if self.state.snapshot.as_ref().is_some_and(|s| !s.running) =>
            {
                Request::JoinFarm {
                    name: self.name.trim().into(),
                    code: Zeroizing::new(self.code.to_string()),
                }
            }
            Some(Dialog::ChangeCacheConfirm)
                if self.state.snapshot.as_ref().is_some_and(|s| !s.running) =>
            {
                Request::ChangeCache {
                    path: self.cache_destination.clone().into(),
                    mode: self.cache_mode,
                }
            }
            Some(Dialog::RouteEnable(enabled)) => Request::RouteEnable {
                path: self.project.trim().into(),
                enabled,
            },
            Some(Dialog::MigrationConfirm) => {
                let Some(migration) = self.state.migration.clone() else {
                    return false;
                };
                Request::MigrateToWrapper(migration)
            }
            Some(Dialog::Confirm(Confirmation::RepositoryTest(_, demo))) => {
                Request::RepositoryTest {
                    path: self.project.trim().into(),
                    demo,
                }
            }
            Some(Dialog::Confirm(c)) => c.request(),
            _ => return false,
        };
        let changing_cache = matches!(request, Request::ChangeCache { .. });
        if !self.state.try_send(request) {
            return false;
        }
        if changing_cache {
            self.state.set_progress_message("Preparing the new cache folder; copying and verifying results if selected. Keep the node stopped until this finishes.");
        }
        self.close_dialog();
        true
    }

    pub(super) fn compose_dialog(&self) -> Vec<Block> {
        let mut b = vec![];
        let Some(dialog) = self.state.dialog else {
            return b;
        };
        let enabled = !self.state.busy;
        match dialog {
            Dialog::Setup | Dialog::JoinFarm => {
                heading(
                    &mut b,
                    if matches!(dialog, Dialog::Setup) {
                        "Set up farm"
                    } else {
                        "Join another farm"
                    },
                );
                note(
                    &mut b,
                    "Only join machines you own and trust. Members can execute build-time code on each other.",
                );
                if matches!(dialog, Dialog::JoinFarm) {
                    note(
                        &mut b,
                        "Get a single-use code from the destination farm's creator. Its node must be running. Stop this node before switching farms.",
                    );
                    if self.state.snapshot.as_ref().is_none_or(|s| s.running) {
                        note(
                            &mut b,
                            "Choose Stop in the Stop/Restart node dialog from the sidebar before switching farms. Cancel this dialog to access that control.",
                        );
                    }
                }
                b.push(Block::Input(Input::Name, "Machine name"));
                b.push(Block::Input(
                    Input::Code,
                    if matches!(dialog, Dialog::Setup) {
                        "Join code (empty creates a farm)"
                    } else {
                        "Join code (required)"
                    },
                ));
                note(
                    &mut b,
                    "Setup does not start the node or change startup. Windows may ask for a private-network firewall exception when you start it.",
                );
            }
            Dialog::JoinFarmConfirm => {
                heading(&mut b, "Leave current farm and join?");
                note(
                    &mut b,
                    "The current identity and known peers will be moved to left-farms. If joining fails, this machine remains outside a farm; the backup is kept, not restored automatically.",
                );
                note(
                    &mut b,
                    "Leaving the creator removes its ability to invite members to the old farm. Other members are not changed. The node must be stopped; joining does not start it or change startup.",
                );
            }
            Dialog::ChangeCache | Dialog::ChangeCacheConfirm => {
                let review = matches!(dialog, Dialog::ChangeCacheConfirm);
                heading(
                    &mut b,
                    if review {
                        "Change cache folder?"
                    } else {
                        "Change cache folder"
                    },
                );
                if let Some(snapshot) = &self.state.snapshot {
                    note(
                        &mut b,
                        format!(
                            "Current folder: {}",
                            super::view::display_path(&snapshot.cache_path)
                        ),
                    );
                }
                if self.state.snapshot.as_ref().is_none_or(|s| s.running) {
                    note(
                        &mut b,
                        "Stop this node using Stop node in the sidebar before changing folders. Cancel this dialog to access that control. Wait for current builds to finish first.",
                    );
                }
                if review {
                    note(&mut b, format!("New folder: {}", self.cache_destination));
                    b.push(Block::Buttons(vec![("Back", Action::EditCache, enabled)]));
                    note(
                        &mut b,
                        if self.cache_mode == crabfarm::cache_admin::ChangeMode::Migrate {
                            "Migrate existing results: copy and verify the encrypted cache before saving the new location. Allow enough free space for the full cache."
                        } else {
                            "Start with an empty cache: future builds repopulate the new folder."
                        },
                    );
                } else {
                    note(
                        &mut b,
                        "Choose an empty, writable folder outside the node data and current cache. An absolute path to a new folder is also accepted.",
                    );
                    b.push(Block::Input(Input::CachePath, "New cache folder"));
                    b.push(Block::Buttons(vec![(
                        "Browse…",
                        Action::BrowseCache,
                        enabled,
                    )]));
                    b.push(Block::Buttons(vec![
                        (
                            "Migrate existing results",
                            Action::CacheMode(crabfarm::cache_admin::ChangeMode::Migrate),
                            enabled,
                        ),
                        (
                            "Start empty",
                            Action::CacheMode(crabfarm::cache_admin::ChangeMode::Empty),
                            enabled,
                        ),
                    ]));
                }
                note(
                    &mut b,
                    "The original folder is retained. If preparation fails, the saved location stays unchanged. Changing folders does not start the node; start it when the change finishes.",
                );
            }
            Dialog::RouteEnable(enabled) => {
                heading(
                    &mut b,
                    if enabled {
                        "Enable wrapper routing?"
                    } else {
                        "Disable repository routing?"
                    },
                );
                note(&mut b, self.project.clone());
                note(
                    &mut b,
                    if enabled {
                        "Enable only repositories you trust. This replaces any Remote Build route for all current and future worktrees on this machine; no project files change. With the dispatcher ready, build, check, test and clippy use wrapper routing. Cargo orchestration, executable linking, program execution, and test execution stay on this machine."
                    } else {
                        "Stop repository routing for all current and future worktrees on this machine. No project files change. Other repositories and the Cargo dispatcher are unaffected."
                    },
                );
            }
            Dialog::MigrationConfirm => {
                heading(&mut b, "Migrate repository to wrapper routing?");
                if let Some(migration) = &self.state.migration {
                    note(
                        &mut b,
                        format!(
                            "Repository/worktree: {}",
                            view::display_path(migration.repository())
                        ),
                    );
                    note(
                        &mut b,
                        format!(
                            "All linked worktrees share route: {}",
                            view::display_path(migration.common_dir())
                        ),
                    );
                    note(
                        &mut b,
                        format!("Saved coordinator: {}", migration.coordinator()),
                    );
                }
                note(
                    &mut b,
                    "This migration replaces the retired coordinator route for the repository and every linked worktree. It allows local Cargo execution and may delegate eligible compiler steps. No build is started by migration. A refreshed dispatcher that blocks legacy routes is required.",
                );
            }
            Dialog::NodeControl => {
                heading(&mut b, "Stop or restart node?");
                note(
                    &mut b,
                    "Would you like to stop or restart this node? Active work may fall back locally. Restart stops the node before starting it again.",
                );
            }
            Dialog::Confirm(c) => {
                heading(&mut b, c.title());
                if matches!(c, Confirmation::RepositoryTest(_, _)) {
                    note(&mut b, &self.project);
                }
                note(&mut b, c.message());
            }
            Dialog::Invite => {
                heading(&mut b, "Invite a trusted machine");
                match self.state.snapshot.as_ref() {
                    None => note(
                        &mut b,
                        "Farm status unavailable. Reopen this dialog after refreshing status.",
                    ),
                    Some(s) if !s.in_farm => {
                        note(&mut b, "Create or join a farm first using the sidebar.")
                    }
                    Some(s) if !s.can_invite => note(
                        &mut b,
                        "Only the machine that created the farm can issue invitations. Open crabfarm on that machine.",
                    ),
                    Some(s) => {
                        note(
                            &mut b,
                            "Only invite machines you own and trust. Members execute each other's build-time code.",
                        );
                        if !s.running {
                            note(
                                &mut b,
                                "Start this node before the other machine joins. Creating a code does not start it.",
                            );
                        }
                        note(
                            &mut b,
                            "Choose how the other machine will reach this machine. Each detected address already includes the crabfarm port.",
                        );
                        if s.invite_addresses.is_empty() {
                            note(
                                &mut b,
                                "No usable address detected. Enter this machine's LAN IP or VPN hostname with its crabfarm port below. Loopback addresses such as localhost only work on this machine.",
                            );
                        } else {
                            note(&mut b, "Detected addresses on this machine");
                            b.push(Block::InviteAddresses(s.invite_addresses.clone()));
                        }
                        note(
                            &mut b,
                            "Same Wi-Fi or wired network: choose the LAN address (often 192.168.x.x or 10.x.x.x). Different networks: choose a VPN address and connect both machines to that VPN, such as Tailscale or WireGuard. Detected addresses have not been tested from the other machine.",
                        );
                        b.push(Block::Input(
                            Input::Address,
                            "This machine's address and port",
                        ));
                        note(
                            &mut b,
                            format!(
                                "Or type hostname:port, IPv4:port or [IPv6]:port. The default port is {}; keep the detected port if it differs. This machine's firewall must allow that TCP port on the chosen network.",
                                crabfarm::proto::DEFAULT_PORT,
                            ),
                        );
                        b.push(Block::Buttons(vec![(
                            "Create single-use code",
                            Action::GenerateInvite,
                            enabled && !self.address.trim().is_empty(),
                        )]));
                        if !self.state.invite.is_empty() {
                            b.push(Block::Secret);
                            b.push(Block::Buttons(vec![
                                (
                                    if self.state.reveal {
                                        "Hide code"
                                    } else {
                                        "Reveal code"
                                    },
                                    Action::RevealInvite,
                                    true,
                                ),
                                ("Copy code", Action::CopyInvite, true),
                            ]));
                            note(
                                &mut b,
                                "Single use · expires in 10 minutes. Copy code, then open crabfarm on the other machine and paste it into Set up farm (or Join another farm). Keep this node running while it joins. Copying places the code on the system clipboard.",
                            );
                        }
                    }
                }
            }
        }
        b
    }
}

pub(super) fn note(b: &mut Vec<Block>, value: impl AsRef<str>) {
    let value = value.as_ref();
    b.push(Block::Text {
        content: text_editor::Content::with_text(value),
        size: super::style::BODY_SIZE,
        height: 0.,
        success: false,
    });
}
pub(super) fn heading(b: &mut Vec<Block>, value: &str) {
    b.push(Block::Text {
        content: text_editor::Content::with_text(value),
        size: 20.,
        height: 0.,
        success: false,
    });
}
