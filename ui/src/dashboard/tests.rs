use super::*;

fn fixture() -> (Dashboard, std::sync::mpsc::Receiver<Request>) {
    let (state, requests, _replies) = State::for_test();
    (Dashboard::with_state(state, window::Id::unique()), requests)
}

#[test]
fn every_page_composes_without_farm_operations() {
    let (mut ui, requests) = fixture();
    for tab in Tab::ALL {
        let _ = ui.update(Message::Act(Action::Tab(tab)));
        assert!(!ui.blocks.is_empty());
        let _ = ui.view(ui.window);
    }
    assert!(requests.try_recv().is_err());
}

#[test]
fn dialogs_block_background_actions_and_clear_secrets() {
    let (mut ui, requests) = fixture();
    let _ = ui.update(Message::Act(Action::Setup));
    let _ = ui.update(Message::Input(
        Input::Code,
        Zeroizing::new("private-code".into()),
    ));
    let _ = ui.update(Message::Act(Action::Start));
    assert!(requests.try_recv().is_err());
    assert_eq!(ui.code.as_str(), "private-code");
    let _ = ui.update(Message::Act(Action::CloseDialog));
    assert!(ui.code.is_empty());
    assert!(ui.state.dialog.is_none());
}

#[test]
fn busy_submission_retains_inputs_and_dialog() {
    let (mut ui, _) = fixture();
    ui.state.dialog = Some(Dialog::Setup);
    ui.code = Zeroizing::new("private-code".into());
    ui.state.busy = true;
    assert!(!ui.submit_dialog());
    assert_eq!(ui.code.as_str(), "private-code");
    assert!(ui.state.dialog.is_some());
}

#[test]
fn text_selection_actions_cannot_edit_metadata() {
    let (mut ui, _) = fixture();
    let original = match &ui.blocks[0] {
        Block::Text { content, .. } => content.text(),
        _ => panic!(),
    };
    let _ = ui.update(Message::Text(
        0,
        text_editor::Action::Edit(text_editor::Edit::Insert('x')),
    ));
    match &ui.blocks[0] {
        Block::Text { content, .. } => assert_eq!(content.text(), original),
        _ => panic!(),
    }
}

#[test]
fn invitations_never_enter_general_selection_content() {
    let (mut ui, _) = fixture();
    ui.state.snapshot = Some(Box::new(backend::Snapshot {
        in_farm: true,
        can_invite: true,
        running: true,
        autostart: None,
        local: None,
        peers: vec![],
        counters: vec![],
        jobs: Some(vec![]),
        settings: Default::default(),
    }));
    ui.state.dialog = Some(Dialog::Invite);
    ui.state.invite = Zeroizing::new("secret-invite".into());
    ui.state.reveal = true;
    ui.rebuild();
    assert!(
        ui.dialog_blocks
            .iter()
            .any(|block| matches!(block, Block::Secret))
    );
    assert!(ui.dialog_blocks.iter().all(|block| match block {
        Block::Text { content, .. } => !content.text().contains("secret-invite"),
        _ => true,
    }));
}

#[test]
fn cancellation_and_escape_recreate_secure_input_and_block_modal_background() {
    let (mut ui, requests) = fixture();
    let _ = ui.update(Message::Act(Action::Setup));
    let generation = ui.code_generation;
    let _ = ui.update(Message::Input(Input::Code, Zeroizing::new("secret".into())));
    let _ = ui.update(Message::Act(Action::Confirm(Confirmation::ClearCache)));
    assert!(matches!(ui.state.dialog, Some(Dialog::Setup)));
    let _ = ui.update(Message::Keyboard(iced::keyboard::Event::KeyPressed {
        key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
        modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
        physical_key: iced::keyboard::key::Physical::Code(iced::keyboard::key::Code::Escape),
        location: iced::keyboard::Location::Standard,
        modifiers: iced::keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    }));
    assert!(ui.state.dialog.is_none() && ui.code.is_empty());
    let _ = ui.update(Message::Act(Action::Setup));
    assert!(ui.code_generation > generation);
    assert!(ui.code.is_empty());
    assert!(requests.try_recv().is_err());
}
