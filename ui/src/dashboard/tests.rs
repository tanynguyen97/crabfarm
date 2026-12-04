use super::*;

fn fixture() -> (Dashboard, std::sync::mpsc::Receiver<Request>) {
    let (state, requests, _replies) = State::for_test();
    (Dashboard::with_state(state, window::Id::unique()), requests)
}

fn snapshot() -> backend::Snapshot {
    backend::Snapshot {
        in_farm: false,
        can_invite: false,
        running: false,
        autostart: None,
        local: None,
        peers: vec![],
        counters: vec![],
        jobs: Some(vec![]),
        settings: Default::default(),
    }
}

fn page_text(ui: &Dashboard) -> String {
    ui.blocks
        .iter()
        .filter_map(|block| match block {
            Block::Text { content, .. } => Some(content.text()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn blocked_farm_switch_explains_how_to_reach_stop_control() {
    let (mut ui, requests) = fixture();
    ui.state.dialog = Some(Dialog::JoinFarm);
    for running in [None, Some(true), Some(false)] {
        ui.state.snapshot = running.map(|running| {
            let mut snapshot = snapshot();
            snapshot.running = running;
            Box::new(snapshot)
        });
        ui.rebuild();
        let text = ui
            .dialog_blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text { content, .. } => Some(content.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            text.contains("Cancel this dialog to access that control"),
            running != Some(false)
        );
    }
    assert!(requests.try_recv().is_err());
}

#[test]
fn input_hints_restore_examples_without_replacing_visible_labels() {
    assert_eq!(
        Input::Address.placeholder("Reachable host:port"),
        "desktop.tailnet:47070"
    );
    assert_eq!(
        Input::Project.placeholder("Repository directory"),
        "Absolute path to a repository or worktree"
    );
    assert_eq!(Input::Name.placeholder("Machine name"), "Machine name");
}

#[test]
fn overview_restores_contextual_guidance_and_prominent_invitation() {
    let (mut ui, requests) = fixture();
    assert!(page_text(&ui).contains("Farm status is unavailable"));
    ui.state.snapshot = Some(Box::new(snapshot()));
    ui.rebuild();
    assert!(page_text(&ui).contains("Set up a farm before starting the node"));
    let invite = ui.blocks.iter().position(|b| matches!(b, Block::Buttons(actions) if actions.iter().any(|(_, a, _)| matches!(a, Action::Invite)))).unwrap();
    let chart = ui
        .blocks
        .iter()
        .position(|b| matches!(b, Block::Chart))
        .unwrap();
    assert!(
        invite < chart,
        "invitation must precede the chart at compact sizes"
    );
    ui.state.snapshot.as_mut().unwrap().in_farm = true;
    ui.rebuild();
    assert!(page_text(&ui).contains("Start the node or check Cargo routing"));
    assert!(requests.try_recv().is_err());
}

#[test]
fn diagnostics_restore_attention_summary_and_human_severity_labels() {
    use crabfarm::doctor::{Finding, Level};
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Projects;
    ui.state.checked = true;
    ui.diagnostic_details = true;
    ui.state.findings = vec![
        Finding {
            level: Level::Ok,
            text: "Healthy".into(),
            hint: None,
            fix: None,
        },
        Finding {
            level: Level::Warn,
            text: "Needs setup".into(),
            hint: Some("Repair hint".into()),
            fix: None,
        },
        Finding {
            level: Level::Problem,
            text: "Unavailable".into(),
            hint: None,
            fix: None,
        },
    ];
    ui.rebuild();
    let text = page_text(&ui);
    assert!(text.contains("3 findings · 2 need attention"));
    assert!(text.contains("Warning: Needs setup") && text.contains("OK: Healthy"));
    assert!(
        text.find("Problem: Unavailable").unwrap() < text.find("Warning: Needs setup").unwrap()
    );
    assert!(text.contains("Repair hint"));
    assert!(requests.try_recv().is_err());
}

#[test]
fn activity_search_remains_available_during_background_work() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Activity;
    ui.state.busy = true;
    ui.activity_page = 2;
    let _ = ui.update(Message::Input(
        Input::Search,
        Zeroizing::new("crate".into()),
    ));
    assert_eq!(ui.search, "crate");
    assert_eq!(ui.activity_page, 0);
    ui.state.dialog = Some(Dialog::Setup);
    let _ = ui.update(Message::Input(
        Input::Search,
        Zeroizing::new("blocked".into()),
    ));
    assert_eq!(ui.search, "crate");
    assert!(requests.try_recv().is_err());
}

#[test]
#[cfg(windows)]
fn tray_page_shortcuts_preserve_open_dialog_and_inputs() {
    let (mut ui, requests) = fixture();
    let _ = ui.update(Message::Act(Action::Setup));
    ui.code = Zeroizing::new("secret".into());
    let generation = ui.code_generation;
    ui.tray_page(Tab::Cache);
    ui.rebuild();
    assert!(ui.state.tab == Tab::Cache);
    assert!(matches!(ui.state.dialog, Some(Dialog::Setup)));
    assert_eq!(ui.code.as_str(), "secret");
    assert_eq!(ui.code_generation, generation);
    assert!(requests.try_recv().is_err());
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
fn node_control_sends_only_the_explicit_stop_or_restart_choice() {
    for action in [Action::Stop, Action::Restart] {
        let (mut ui, requests) = fixture();
        let _ = ui.update(Message::Act(Action::NodeControl));
        assert!(matches!(ui.state.dialog, Some(Dialog::NodeControl)));
        let _ = ui.update(Message::Act(Action::Submit));
        assert!(requests.try_recv().is_err());
        assert!(ui.state.dialog.is_some());
        let _ = ui.update(Message::Act(action));
        match action {
            Action::Stop => assert!(matches!(requests.try_recv(), Ok(Request::Stop))),
            Action::Restart => assert!(matches!(requests.try_recv(), Ok(Request::Restart))),
            _ => unreachable!(),
        }
        assert!(requests.try_recv().is_err());
        assert!(ui.state.busy);
        assert!(ui.state.dialog.is_none());
    }
}

#[test]
fn node_choices_require_the_dialog_and_retain_it_when_not_accepted() {
    for action in [Action::Stop, Action::Restart] {
        let (mut ui, requests) = fixture();
        for dialog in [
            None,
            Some(Dialog::Setup),
            Some(Dialog::Confirm(Confirmation::ClearCache)),
        ] {
            ui.state.dialog = dialog;
            let _ = ui.update(Message::Act(action));
            assert!(requests.try_recv().is_err());
        }
        ui.state.dialog = Some(Dialog::NodeControl);
        ui.state.busy = true;
        let _ = ui.update(Message::Act(action));
        assert!(requests.try_recv().is_err());
        assert!(matches!(ui.state.dialog, Some(Dialog::NodeControl)));
        let _ = ui.update(Message::Act(Action::CloseDialog));
        assert!(ui.state.dialog.is_none());
        ui.state.busy = false;
        let _ = ui.update(Message::Act(action));
        assert!(requests.try_recv().is_err());

        ui.state.dialog = Some(Dialog::NodeControl);
        ui.state.send(Request::Snapshot);
        ui.state.busy = false; // A queued background poll does not disable controls.
        let _ = ui.update(Message::Act(action));
        assert!(matches!(ui.state.dialog, Some(Dialog::NodeControl)));
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        assert!(requests.try_recv().is_err());
    }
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
#[test]
fn activity_pages_bound_editor_work_and_retain_all_jobs_via_paging() {
    let (mut state, _, _) = State::for_test();
    state.tab = Tab::Activity;
    state.snapshot = Some(Box::new(backend::Snapshot {
        in_farm: true,
        can_invite: false,
        running: true,
        autostart: None,
        local: Some(crabfarm::proto::Status {
            node_id: crabfarm::proto::NodeId([0; 16]),
            node_name: "fixture".into(),
            host_triple: "fixture".into(),
            slots_total: 1,
            slots_busy: 0,
            queue_len: 0,
            speed: 100,
            toolchains: vec![],
            targets: vec![],
            accepting: true,
        }),
        peers: vec![],
        counters: vec![],
        settings: Default::default(),
        jobs: Some(
            (0..60)
                .map(|i| crabfarm::proto::JobActivity {
                    job_id: crabfarm::proto::JobId([0; 16]),
                    crate_name: format!("fixture_{i}"),
                    started_unix_ms: i,
                    elapsed_ms: 0,
                    destination: None,
                    state: crabfarm::proto::JobState::Queued,
                    local_reason: None,
                })
                .collect(),
        ),
    }));
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    for (page, count) in [(0, 25), (1, 25), (2, 10)] {
        ui.activity_page = page;
        ui.rebuild();
        let rows: Vec<_> = ui
            .blocks
            .iter()
            .filter_map(|b| {
                if let Block::JobRow(cells) = b {
                    Some(cells)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(rows.len(), count + 1, "one header plus a bounded data page");
        assert_eq!(rows[1][0].text(), format!("fixture_{}", page * 25));
    }
}

#[test]
fn diagnostics_default_view_hides_healthy_checks_and_has_one_check_action() {
    use crabfarm::doctor::{Finding, Level};
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Projects;
    ui.state.findings = vec![Finding {
        level: Level::Ok,
        text: "Healthy internal check".into(),
        hint: Some("Verbose internal hint".into()),
        fix: None,
    }];
    ui.rebuild();
    let text = page_text(&ui);
    assert!(!text.contains("Healthy internal check"));
    assert!(!text.contains("1 · Install"));
    let checks = ui
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Buttons(actions) => Some(actions),
            _ => None,
        })
        .flatten()
        .filter(|(_, a, _)| matches!(a, Action::Diagnostics))
        .count();
    assert_eq!(checks, 1, "checks must not be repeated on the page");
    assert!(requests.try_recv().is_err());
}

#[test]
fn maintenance_queues_one_operation_and_checks_use_the_selected_repository() {
    let (mut ui, requests) = fixture();
    ui.project = "O:/trusted-repository".into();
    let _ = ui.update(Message::Act(Action::Maintenance));
    assert!(
        matches!(requests.try_recv(), Ok(Request::Maintenance(Some(path))) if path == std::path::Path::new("O:/trusted-repository"))
    );
    assert!(ui.state.busy);
    let _ = ui.update(Message::Act(Action::Maintenance));
    assert!(requests.try_recv().is_err());
    ui.state.busy = false;
    let _ = ui.update(Message::Act(Action::Diagnostics));
    assert!(
        matches!(requests.try_recv(), Ok(Request::Diagnostics(Some(path))) if path == std::path::Path::new("O:/trusted-repository"))
    );
}

#[test]
fn changing_repository_clears_previous_readiness_and_findings() {
    let (mut ui, requests) = fixture();
    ui.state.checked = true;
    ui.state.routing = Some(Default::default());
    ui.state.maintenance_message = "Checks passed".into();
    let _ = ui.update(Message::Input(
        Input::Project,
        Zeroizing::new("O:/another-repository".into()),
    ));
    assert!(!ui.state.checked);
    assert!(ui.state.routing.is_none());
    assert!(ui.state.maintenance_message.is_empty());
    assert!(requests.try_recv().is_err());
}

#[test]
fn details_and_advanced_controls_expand_without_backend_operations() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Projects;
    let _ = ui.update(Message::Act(Action::DiagnosticDetails));
    let _ = ui.update(Message::Act(Action::AdvancedSetup));
    assert!(ui.diagnostic_details && ui.advanced_setup);
    assert!(page_text(&ui).contains("Diagnostic details"));
    assert!(requests.try_recv().is_err());
}
