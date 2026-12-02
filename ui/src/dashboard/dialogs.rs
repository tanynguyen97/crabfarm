//! Dialog content and shared modal layout. Dashboard owns actions and input state.
use super::{Action, Dashboard};
use crate::{backend::Request, state::Dialog};
use gpui_kit::{
    component::ActiveTheme,
    component::button::ButtonVariants,
    component::input::{Input, InputState},
    prelude::*,
    *,
};
use zeroize::Zeroizing;

impl Dashboard {
    pub(super) fn open_dialog(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match dialog {
            Dialog::RouteEnable(_) => window.blur(cx),
            Dialog::Setup => {
                self.join_code = Some(cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("Leave empty to create a farm")
                        .masked(true)
                }));
                self.name.update(cx, |input, cx| input.focus(window, cx));
            }
            Dialog::Invite => {
                self.address.update(cx, |input, cx| input.focus(window, cx));
            }
            Dialog::Confirm(_) => window.blur(cx),
        }
        self.state.dialog = Some(dialog);
    }

    pub(super) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        // Destroy the password input: no editor/undo history across dialogs.
        if let Some(input) = self.join_code.take() {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.state.close_dialog();
    }

    /// False means submission was ignored; no focus or dialog state was changed.
    pub(super) fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.state.busy {
            return false;
        }
        let request = match self.state.dialog {
            Some(Dialog::RouteEnable(enabled)) => Request::RouteEnable {
                path: self.project.read(cx).value().trim().into(),
                enabled,
            },
            Some(Dialog::Setup) => Request::Setup {
                name: self.name.read(cx).value().trim().to_string(),
                code: Zeroizing::new(
                    self.join_code
                        .as_ref()
                        .map(|input| input.read(cx).value().to_string())
                        .unwrap_or_default(),
                ),
            },
            Some(Dialog::Confirm(confirmation)) => confirmation.request(),
            _ => return false,
        };
        if !self.state.try_send(request) {
            return false;
        }
        self.close_dialog(window, cx);
        true
    }

    pub(super) fn dialog(&self, dialog: Dialog, cx: &Context<Self>) -> AnyElement {
        let enabled = !self.state.busy;
        let body = self
            .card(cx)
            .id("dialog-body")
            .test_support()
            .w(px(460.))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .p_6()
            .gap_4()
            .shadow_lg();
        let body = match dialog {
            Dialog::RouteEnable(route_enabled) => body
                .child(div().text_xl().child(self.text(if route_enabled { "Enable repository routing?" } else { "Disable repository routing?" })))
                .child(self.text(self.project.read(cx).value().to_string()))
                .child(self.text("Applies to this Git repository and all current/future worktrees on this machine. No project files change. Build, check, test and clippy are routed; test execution and linking stay local. Only enable repositories you trust."))
                .child(self.button("route-confirm", "Confirm", Action::Submit, enabled, cx).primary()),
            Dialog::Setup => self.setup_content(body, enabled, cx),
            Dialog::Invite => self.invite_content(body, enabled, cx),
            Dialog::Confirm(confirmation) => body
                .child(div().text_xl().child(self.text(confirmation.title())))
                .child(self.text(confirmation.message()))
                .child(self.button("confirm", "Confirm", Action::Submit, enabled, cx).primary()),
        };
        div()
            .id("dialog-overlay")
            .test_support()
            .absolute()
            .inset_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .bg(rgba(0x00000066))
            .occlude()
            .child(body.child(self.button(
                "dialog-cancel",
                "Cancel",
                Action::CloseDialog,
                true,
                cx,
            )))
            .into_any_element()
    }

    fn setup_content<B: ParentElement>(&self, body: B, enabled: bool, cx: &Context<Self>) -> B {
        let mut body = body.child(div().text_xl().child(self.text("Set up farm")))
            .child(self.text("Only join machines you own and trust. Members can execute build-time code on each other."))
            .child(self.text("Machine name"))
            .child(Input::new(&self.name).id("machine-name").aria_label("Machine name").disabled(!enabled))
            .child(self.text("Join code (leave empty to create a farm)"));
        if let Some(input) = &self.join_code {
            body = body.child(
                Input::new(input)
                    .id("join-code")
                    .aria_label("Join code")
                    .disabled(!enabled),
            );
        }
        body.child(self.note("Setup does not start the node or enable startup. Windows may ask for a private-network firewall exception when you start it.", cx))
            .child(self.button("setup-submit", "Create / join", Action::Submit, enabled, cx).primary())
    }

    fn invite_content<B: ParentElement>(&self, body: B, enabled: bool, cx: &Context<Self>) -> B {
        let body = body.child(div().text_xl().child(self.text("Invite a trusted machine")));
        let Some(snapshot) = &self.state.snapshot else {
            return body.child(self.text("Refresh status before creating an invitation."));
        };
        if !snapshot.in_farm {
            return body.child(
                self.text("Create or join a farm first using Create / join farm in the sidebar."),
            );
        }
        if !snapshot.can_invite {
            return body.child(self.text("Only the machine that created this farm can issue invitations. Open crabfarm on that machine to invite another member."));
        }
        let body = if !snapshot.running {
            body.child(self.text("Start this node before the other machine uses the code to join. Creating a code does not start it automatically."))
        } else {
            body
        };
        let body = body
            .child(self.text("Only invite machines you own and trust. Members execute each other's build-time code."))
            .child(self.text("Reachable host:port"))
            .child(
                Input::new(&self.address)
                    .id("invite-address")
                    .aria_label("Reachable host:port")
                    .disabled(!enabled),
            )
            .child(self.button(
                "invite-generate",
                "Create single-use code",
                Action::GenerateInvite,
                enabled,
                cx,
            ).primary());
        if self.state.invite.is_empty() {
            return body;
        }
        // Generated codes never enter the text editor or its undo/clipboard history.
        let (code, label) = if self.state.reveal {
            (self.state.invite.to_string(), "Hide code")
        } else {
            ("••••••••••••••••••••••••".into(), "Reveal code")
        };
        body.child(
            div()
                .id("invite-code-display")
                .test_support()
                .p_3()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(code),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(self.button("invite-reveal", label, Action::RevealInvite, true, cx))
                .child(
                    self.button("invite-copy", "Copy code", Action::CopyInvite, true, cx)
                        .primary(),
                ),
        )
        .child(self.note(
            "Single use · expires in 10 minutes. Copying places it on your system clipboard.",
            cx,
        ))
    }
}
