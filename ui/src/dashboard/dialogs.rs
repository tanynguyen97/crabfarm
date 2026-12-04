use super::*;

impl Dashboard {
    pub(super) fn open_dialog(&mut self, dialog: Dialog) -> Task<Message> {
        if matches!(dialog, Dialog::Setup | Dialog::JoinFarm) {
            self.code.zeroize();
            self.code_generation += 1;
        }
        self.state.dialog = Some(dialog);
        match dialog {
            Dialog::Setup | Dialog::JoinFarm => {
                iced::widget::operation::focus(iced::widget::Id::new("machine-name"))
            }
            Dialog::Invite => {
                iced::widget::operation::focus(iced::widget::Id::new("invite-address"))
            }
            _ => iced::widget::operation::focus(iced::widget::Id::unique()),
        }
    }
    pub(super) fn close_dialog(&mut self) {
        self.code.zeroize();
        self.code_generation += 1;
        self.state.close_dialog();
    }
    pub(super) fn submit_dialog(&mut self) -> bool {
        if self.state.busy {
            return false;
        }
        if matches!(self.state.dialog, Some(Dialog::JoinFarm)) {
            if crabfarm::farm::validate_node_name(self.name.trim()).is_err()
                || crabfarm::farm::JoinCode::parse(self.code.trim()).is_err()
            {
                self.state.message = "Enter a valid machine name and join code.".into();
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
            Some(Dialog::RouteEnable(enabled)) => Request::RouteEnable {
                path: self.project.trim().into(),
                enabled,
            },
            Some(Dialog::Confirm(c)) => c.request(),
            _ => return false,
        };
        if !self.state.try_send(request) {
            return false;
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
            Dialog::RouteEnable(enabled) => {
                heading(
                    &mut b,
                    if enabled {
                        "Enable repository routing?"
                    } else {
                        "Disable repository routing?"
                    },
                );
                note(&mut b, self.project.clone());
                note(
                    &mut b,
                    "Applies to this Git repository and all current/future worktrees on this machine. No project files change. Build, check, test and clippy are routed; execution and linking stay local. Only enable repositories you trust.",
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
                        b.push(Block::Input(Input::Address, "Reachable host:port"));
                        b.push(Block::Buttons(vec![(
                            "Create single-use code",
                            Action::GenerateInvite,
                            enabled,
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
                                "Single use · expires in 10 minutes. Copying places it on the system clipboard.",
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
        size: 14.,
        height: 0.,
    });
}
pub(super) fn heading(b: &mut Vec<Block>, value: &str) {
    b.push(Block::Text {
        content: text_editor::Content::with_text(value),
        size: 20.,
        height: 0.,
    });
}
