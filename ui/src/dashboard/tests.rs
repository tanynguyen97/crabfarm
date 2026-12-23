use super::*;

fn fixture() -> (Dashboard, std::sync::mpsc::Receiver<Request>) {
    let (state, requests, _replies) = State::for_test();
    (Dashboard::with_state(state, window::Id::unique()), requests)
}

pub(super) fn snapshot() -> backend::Snapshot {
    backend::Snapshot {
        repositories: vec![],
        in_farm: false,
        can_invite: false,
        invite_addresses: vec![],
        running: false,
        autostart: Err(crate::backend::StartupUnavailable::DataHome),
        local: None,
        peers: vec![],
        counters: vec![],
        jobs: Some(Default::default()),
        settings: Default::default(),
        cache_path: std::path::absolute("fixture-cache").unwrap(),
    }
}

#[test]
fn repositories_tab_remembers_entries_and_requires_confirmation_before_testing() {
    let (state, requests, _) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    let mut saved = snapshot();
    saved.repositories.push(crabfarm::repositories::Repository {
        path: std::env::temp_dir().join("trusted-repository"),
        enabled: true,
        available: true,
        coordinator: None,
    });
    ui.state.snapshot = Some(Box::new(saved));
    let _ = ui.update(Message::Act(Action::Tab(Tab::Repositories)));
    assert!(page_text(&ui).contains("trusted-repository"));
    assert!(ui.blocks.iter().any(|block| matches!(block, Block::Buttons(actions) if actions.iter().any(|(_, action, enabled)| matches!(action, Action::Confirm(Confirmation::RepositoryTest(0, true))) && *enabled))));
    let _ = ui.update(Message::Act(Action::Confirm(Confirmation::RepositoryTest(
        0, true,
    ))));
    assert!(requests.try_recv().is_err());
    let _ = ui.update(Message::Act(Action::Submit));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::RepositoryTest { demo: true, .. })
    ));
}

#[cfg(windows)]
#[test]
fn repository_test_dialog_and_result_use_readable_matching_paths() {
    let (mut ui, _) = fixture();
    ui.state.tab = Tab::Repositories;
    let mut saved = snapshot();
    saved.repositories.push(crabfarm::repositories::Repository {
        path: r"\\?\O:\CodingRepos\claude-code-mux".into(),
        enabled: true,
        available: true,
        coordinator: None,
    });
    ui.state.snapshot = Some(Box::new(saved));
    let _ = ui.update(Message::Act(Action::Confirm(Confirmation::RepositoryTest(
        0, true,
    ))));
    let dialog = ui.compose_dialog();
    assert!(dialog.iter().any(|block| matches!(block, Block::Text { content, .. } if content.text() == r"O:\CodingRepos\claude-code-mux")));
    ui.close_dialog();
    ui.state
        .repository_tests
        .insert(r"O:\CodingRepos\claude-code-mux".into(), "Demo passed");
    ui.rebuild();
    assert!(page_text(&ui).contains("Latest compile test result"));
    assert!(page_text(&ui).contains("Demo passed"));
}

#[test]
fn repositories_offer_direct_actions_without_a_selection_step() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Repositories;
    let mut saved = snapshot();
    for (name, enabled) in [("enabled-repository", true), ("disabled-repository", false)] {
        saved.repositories.push(crabfarm::repositories::Repository {
            path: std::path::absolute(name).unwrap(),
            enabled,
            available: true,
            coordinator: None,
        });
    }
    ui.state.snapshot = Some(Box::new(saved));
    ui.rebuild();
    for (index, routing_label) in [(0, "Disable repository…"), (1, "Enable repository…")] {
        let actions = ui.blocks.iter().find_map(|block| match block {
            Block::Buttons(actions) if actions.iter().any(|(_, action, _)| {
                matches!(action, Action::Confirm(Confirmation::RepositoryTest(i, false)) if *i == index)
            }) => Some(actions),
            _ => None,
        }).expect("each repository needs its own actions");
        assert_eq!(
            actions
                .iter()
                .map(|(label, _, _)| *label)
                .collect::<Vec<_>>(),
            vec![
                routing_label,
                "Check only",
                "Set up & repair",
                "Test repository…",
                "Test demo worktree…"
            ],
            "repository actions must be available directly instead of through Select repository"
        );
    }
    assert!(ui.project.is_empty());
    assert!(requests.try_recv().is_err());
}

#[test]
fn repositories_show_names_and_readable_paths_before_machine_setup() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Repositories;
    let mut saved = snapshot();
    let path = if cfg!(windows) {
        std::path::PathBuf::from(r"\\?\O:\CodingRepos\claude-code-mux")
    } else {
        std::path::PathBuf::from("/work/claude-code-mux")
    };
    saved.repositories.push(crabfarm::repositories::Repository {
        path: path.clone(),
        enabled: true,
        available: true,
        coordinator: None,
    });
    ui.state.snapshot = Some(Box::new(saved));
    ui.rebuild();
    let text = page_text(&ui);
    assert!(ui.blocks.iter().any(|block| matches!(block,
        Block::Text { content, size: style::SUBHEADING_SIZE, .. } if content.text() == "claude-code-mux"
    )));
    assert!(text.contains(&view::display_path(&path)));
    if cfg!(windows) {
        assert!(!text.contains(r"\\?\"));
    }
    let heading_index = |title: &str| {
        ui.blocks
            .iter()
            .position(|block| {
                matches!(block,
                    Block::Text { content, .. } if content.text() == title
                )
            })
            .unwrap()
    };
    assert!(heading_index("Choose a repository") < heading_index("claude-code-mux"));
    assert!(!page_text(&ui).contains("Cargo dispatcher"));
    assert!(ui.project.is_empty());
    assert!(!page_text(&ui).contains("Selected"));
    assert!(requests.try_recv().is_err());
}

fn repository_row_action(ui: &Dashboard, index: usize, label: &str) -> (Action, bool) {
    ui.blocks
        .iter()
        .find_map(|block| {
            let Block::Buttons(actions) = block else {
                return None;
            };
            let card = actions.iter().any(|(_, action, _)| {
                matches!(action, Action::Confirm(Confirmation::RepositoryTest(i, false)) if *i == index)
            });
            actions.iter().find_map(|(text, action, enabled)| {
                (card && *text == label).then_some((*action, *enabled))
            })
        })
        .expect("repository row action must exist")
}

#[test]
fn filtered_repository_actions_keep_their_inventory_index() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Repositories;
    let mut saved = snapshot();
    for (name, enabled) in [("hidden-folder", false), ("visible-folder", true)] {
        saved.repositories.push(crabfarm::repositories::Repository {
            path: std::path::absolute(name).unwrap(),
            enabled,
            available: true,
            coordinator: None,
        });
    }
    ui.state.snapshot = Some(Box::new(saved));
    ui.rebuild();
    let _ = ui.update(Message::Act(Action::RepositoryFilter(
        RepositoryFilter::Enabled,
    )));
    assert!(!page_text(&ui).contains("hidden-folder"));
    assert!(page_text(&ui).contains("visible-folder"));
    let remote = ui
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Buttons(actions) => actions.iter().find_map(|(label, action, enabled)| {
                (*label == "Remote Build…" && *enabled).then_some(*action)
            }),
            _ => None,
        })
        .expect("Remote Build must be visible without expanding Actions");
    let _ = ui.update(Message::Act(remote));
    assert!(ui.project.ends_with("visible-folder"));
    assert!(ui.state.routing_loading());
    assert!(
        requests.try_recv().is_err(),
        "no diagnostics or route writes"
    );
    let (action, _) = repository_row_action(&ui, 1, "Check only");
    let _ = ui.update(Message::Act(action));
    assert!(
        matches!(requests.try_recv(), Ok(Request::Diagnostics(Some(path))) if path.ends_with("visible-folder"))
    );
}

#[test]
fn repository_row_checks_and_repairs_use_the_clicked_path() {
    for label in ["Check only", "Set up & repair"] {
        let (mut ui, requests) = fixture();
        ui.state.tab = Tab::Repositories;
        let mut saved = snapshot();
        let path = std::path::absolute("clicked-repository").unwrap();
        saved.repositories.push(crabfarm::repositories::Repository {
            path: path.clone(),
            enabled: false,
            available: true,
            coordinator: None,
        });
        ui.state.snapshot = Some(Box::new(saved));
        ui.project = "different-repository".into();
        ui.state.repository_checks.checked = true;
        ui.state.routing = Some(repository_status(true));
        ui.rebuild();
        let (action, enabled) = repository_row_action(&ui, 0, label);
        assert!(enabled);
        let _ = ui.update(Message::Act(action));
        let request = requests.try_recv().unwrap();
        match (label, request) {
            ("Check only", Request::Diagnostics(Some(actual)))
            | ("Set up & repair", Request::Maintenance(Some(actual))) => assert_eq!(actual, path),
            _ => panic!("card action queued the wrong request"),
        }
        assert_eq!(ui.project, view::display_path(&path));
        assert!(!ui.state.repository_checks.checked && ui.state.routing.is_none());
        assert!(!page_text(&ui).contains("Diagnostics"));
        assert!(page_text(&ui).contains(ui.state.check_progress(true).unwrap()));
        assert!(ui.state.busy);
        let _ = ui.update(Message::Act(action));
        assert!(
            requests.try_recv().is_err(),
            "busy actions cannot run twice"
        );
        assert!(!repository_row_action(&ui, 0, label).1);
    }
}

#[test]
fn repository_row_routing_is_confirmed_and_keeps_the_clicked_path() {
    for enabled in [false, true] {
        let (mut ui, requests) = fixture();
        ui.state.tab = Tab::Repositories;
        let path = std::path::absolute("clicked-repository").unwrap();
        let mut saved = snapshot();
        saved.repositories.push(crabfarm::repositories::Repository {
            path: path.clone(),
            enabled,
            available: true,
            coordinator: None,
        });
        ui.state.snapshot = Some(Box::new(saved));
        ui.project = "different-repository".into();
        ui.rebuild();
        let label = if enabled {
            "Disable repository…"
        } else {
            "Enable repository…"
        };
        let (action, actionable) = repository_row_action(&ui, 0, label);
        assert!(actionable);
        let _ = ui.update(Message::Act(action));
        assert!(matches!(ui.state.dialog, Some(Dialog::RouteEnable(value)) if value != enabled));
        assert!(
            requests.try_recv().is_err(),
            "confirmation must not mutate routing"
        );
        assert!(ui.compose_dialog().iter().any(|block| matches!(block,
            Block::Text { content, .. } if content.text() == view::display_path(&path)
        )));
        let _ = ui.update(Message::Act(Action::CloseDialog));
        assert!(
            requests.try_recv().is_err(),
            "cancel must not mutate routing"
        );
        let _ = ui.update(Message::Act(action));
        // A refreshed inventory must not retarget an already-open confirmation.
        ui.state.snapshot.as_mut().unwrap().repositories[0].path =
            std::path::absolute("replacement").unwrap();
        let _ = ui.update(Message::Act(Action::Submit));
        assert!(
            matches!(requests.try_recv(), Ok(Request::RouteEnable { path: actual, enabled: value }) if actual == path && value != enabled)
        );
    }
}

#[test]
fn repository_row_routing_result_updates_its_actions_without_waiting_for_status() {
    for enabled in [false, true] {
        let (state, requests, replies) = State::for_test();
        let mut ui = Dashboard::with_state(state, window::Id::unique());
        ui.state.tab = Tab::Repositories;
        let mut saved = snapshot();
        let path = std::path::absolute("clicked-repository").unwrap();
        saved.repositories.push(crabfarm::repositories::Repository {
            path: path.clone(),
            enabled,
            available: true,
            coordinator: None,
        });
        ui.state.snapshot = Some(Box::new(saved));
        ui.rebuild();
        let label = if enabled {
            "Disable repository…"
        } else {
            "Enable repository…"
        };
        let (action, _) = repository_row_action(&ui, 0, label);
        let _ = ui.update(Message::Act(action));
        let _ = ui.update(Message::Act(Action::Submit));
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::RouteEnable { .. })
        ));
        replies
            .send(Ok(backend::Reply::Route(crabfarm::route::Status {
                common_dir: Some(path.join(".git")),
                ..repository_status(!enabled)
            })))
            .unwrap();
        let _ = ui.update(Message::Tick);
        assert_eq!(
            ui.state.snapshot.as_ref().unwrap().repositories[0].enabled,
            !enabled
        );
        let next_label = if enabled {
            "Enable repository…"
        } else {
            "Disable repository…"
        };
        assert!(repository_row_action(&ui, 0, next_label).1);
        assert_eq!(
            repository_row_action(&ui, 0, "Test repository…").1,
            !enabled
        );
    }
}

#[test]
fn unavailable_and_busy_repository_rows_cannot_run_actions() {
    for (available, busy) in [(false, false), (true, true)] {
        let (mut ui, requests) = fixture();
        ui.state.tab = Tab::Repositories;
        let mut saved = snapshot();
        saved.repositories.push(crabfarm::repositories::Repository {
            path: std::path::absolute("blocked-repository").unwrap(),
            enabled: true,
            available,
            coordinator: None,
        });
        ui.state.snapshot = Some(Box::new(saved));
        ui.state.busy = busy;
        ui.rebuild();
        for label in ["Disable repository…", "Check only", "Set up & repair"] {
            let (action, enabled) = repository_row_action(&ui, 0, label);
            assert!(!enabled);
            let _ = ui.update(Message::Act(action));
            assert!(ui.state.dialog.is_none());
            assert!(ui.project.is_empty());
            assert!(requests.try_recv().is_err());
        }
    }
}

#[test]
fn repository_inventory_explains_disabled_tests_and_unknown_status() {
    let (mut ui, _) = fixture();
    ui.state.tab = Tab::Repositories;
    ui.rebuild();
    assert!(page_text(&ui).contains("Repository inventory is unavailable"));
    let mut saved = snapshot();
    for (name, available, enabled) in [
        ("disabled", true, false),
        ("missing", false, true),
        ("ready", true, true),
    ] {
        saved.repositories.push(crabfarm::repositories::Repository {
            path: std::path::absolute(name).unwrap(),
            available,
            enabled,
            coordinator: None,
        });
    }
    ui.state.snapshot = Some(Box::new(saved));
    ui.rebuild();
    let text = page_text(&ui);
    assert!(text.contains("3 remembered · 2 enabled · 1 unavailable"));
    assert!(text.contains("Enable routing to run compile tests"));
    assert!(text.contains("choose an existing repository or worktree"));
    for busy in [false, true] {
        ui.state.busy = busy;
        ui.rebuild();
        let tests: Vec<_> = ui
            .blocks
            .iter()
            .flat_map(|block| match block {
                Block::Buttons(actions) => actions
                    .iter()
                    .filter_map(|(_, action, enabled)| {
                        if let Action::Confirm(Confirmation::RepositoryTest(index, _)) = action {
                            Some((*index, *enabled))
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>(),
                _ => vec![],
            })
            .collect();
        assert_eq!(tests.len(), 6);
        assert!(
            tests
                .iter()
                .all(|(index, enabled)| *enabled == (*index == 2 && !busy))
        );
    }
}

#[cfg(windows)]
#[test]
fn repository_folder_selection_displays_readable_local_and_unc_paths() {
    for (raw, readable) in [
        (
            r"\\?\O:\CodingRepos\claude-code-mux",
            r"O:\CodingRepos\claude-code-mux",
        ),
        (
            r"\\?\UNC\server\share\repository",
            r"\\server\share\repository",
        ),
    ] {
        let (mut ui, _) = fixture();
        let _ = ui.update(Message::Folder(Some(raw.into())));
        assert_eq!(ui.project, readable);
    }
}

fn page_text(ui: &Dashboard) -> String {
    ui.blocks
        .iter()
        .filter_map(|block| match block {
            Block::Text { content, .. } => Some(content.text()),
            Block::LocalDecisions(decisions) => Some(
                decisions
                    .iter()
                    .map(|decision| decision.line())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            Block::CompileChart(chart) => Some(
                chart
                    .bands
                    .iter()
                    .map(|band| {
                        format!(
                            "{}\n{}",
                            band.label,
                            band.samples
                                .iter()
                                .zip(view::compile_chart::DESTINATIONS)
                                .map(|(sample, (name, _))| sample.detail(name))
                                .collect::<Vec<_>>()
                                .join("\n")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            Block::MachineTest(test) => Some(format!(
                "{}\n{}\n{}",
                test.title,
                test.detail,
                test.result.as_deref().unwrap_or("")
            )),
            Block::Badges(labels) => Some(
                labels
                    .iter()
                    .map(Badge::label)
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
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
                Block::Badges(labels) => Some(
                    labels
                        .iter()
                        .map(Badge::label)
                        .collect::<Vec<_>>()
                        .join(" · "),
                ),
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
        "192.168.1.25:47070 or buildbox.tailnet:47070"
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
    ui.state.tab = Tab::Settings;
    ui.settings_section = SettingsSection::MachineSetup;
    ui.state.machine_checks.checked = true;
    ui.diagnostic_details = true;
    ui.state.machine_checks.findings = vec![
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
    assert_eq!(text.matches("Warning: Needs setup").count(), 1);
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
fn tray_page_shortcuts_preserve_open_dialog_and_inputs() {
    let (mut ui, requests) = fixture();
    let _ = ui.update(Message::Act(Action::Setup));
    ui.code = Zeroizing::new("secret".into());
    let generation = ui.code_generation;
    ui.tray_page(Tab::Settings);
    ui.rebuild();
    assert!(ui.state.tab == Tab::Settings);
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
    let headings = [
        "Appearance",
        "Node capacity",
        "Cargo dispatcher",
        "Cache settings",
        "Startup at sign-in",
        "Software updates",
    ];
    ui.serving_slots = Some("7".into());
    ui.cache_settings.results = Some("3".into());
    ui.project = "selected-repository".into();
    for busy in [false, true] {
        ui.state.busy = busy;
        for (section, heading) in SettingsSection::ALL.into_iter().zip(headings) {
            let _ = ui.update(Message::Act(Action::SettingsSection(section)));
            assert!(ui.state.tab == Tab::Settings);
            assert!(ui.settings_section == section);
            assert!(matches!(ui.blocks.get(1), Some(Block::SettingsNavigation)));
            let text = page_text(&ui);
            assert!(
                text.contains(heading),
                "selected subtab must show its controls"
            );
            for other in headings.into_iter().filter(|other| *other != heading) {
                assert!(!text.contains(other), "other subtabs must stay hidden");
            }
            let _ = ui.update(Message::Act(Action::Tab(Tab::Machines)));
            let _ = ui.update(Message::Act(Action::Tab(Tab::Settings)));
            assert!(ui.settings_section == section);
        }
    }
    assert_eq!(ui.serving_slots.as_deref(), Some("7"));
    assert_eq!(ui.cache_settings.results.as_deref(), Some("3"));
    assert_eq!(ui.project, "selected-repository");
    assert!(requests.try_recv().is_err());
}

#[test]
fn software_updates_allow_manual_checks_without_installation_support() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Settings;
    ui.settings_section = SettingsSection::Updates;
    ui.rebuild();
    assert!(page_text(&ui).contains("Last checked: Never"));
    assert!(ui.blocks.iter().any(|block| matches!(block,
        Block::Buttons(actions) if actions.iter().any(|(label, action, enabled)|
            *label == "View releases and changelog" && matches!(action, Action::OpenReleases) && *enabled)
    )));
    let enabled = ui.blocks.iter().find_map(|block| match block {
        Block::Buttons(actions) => actions.iter().find_map(|(label, action, enabled)| {
            (*label == "Check for updates" && matches!(action, Action::CheckUpdate))
                .then_some(*enabled)
        }),
        _ => None,
    });
    assert!(
        !ui.updates.enabled(),
        "fixture must not support installing updates"
    );
    assert_eq!(enabled, Some(true));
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
    let _ = ui.update(Message::Act(Action::SettingsSection(
        SettingsSection::Cache,
    )));
    assert!(ui.settings_section == SettingsSection::Appearance);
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
        repositories: vec![],
        in_farm: true,
        can_invite: true,
        invite_addresses: vec![],
        running: true,
        autostart: Err(crate::backend::StartupUnavailable::DataHome),
        local: None,
        peers: vec![],
        counters: vec![],
        jobs: Some(Default::default()),
        settings: Default::default(),
        cache_path: std::path::absolute("fixture-cache").unwrap(),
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
        repositories: vec![],
        in_farm: true,
        can_invite: false,
        invite_addresses: vec![],
        running: true,
        autostart: Err(crate::backend::StartupUnavailable::DataHome),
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
        cache_path: std::path::absolute("fixture-cache").unwrap(),
        jobs: Some(
            (0..60)
                .map(|i| crabfarm::proto::JobActivity {
                    job_id: crabfarm::proto::JobId([i as u8; 16]),
                    crate_name: format!("fixture_{i}"),
                    started_unix_ms: i,
                    elapsed_ms: 0,
                    destination: Some(crabfarm::proto::JobDestination::Serving(
                        crabfarm::proto::NodeId([2; 16]),
                    )),
                    state: crabfarm::proto::JobState::Queued,
                    local_reason: None,
                    repo_name: Some(format!("repo_{i}")),
                })
                .collect::<Vec<_>>()
                .into(),
        ),
    }));
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    for (page, count) in [(0, 20), (1, 20), (2, 20)] {
        ui.activity_page = page;
        ui.rebuild();
        let rows: Vec<_> = ui
            .blocks
            .iter()
            .filter_map(|b| {
                if let Block::JobRow { cells, .. } = b {
                    Some(cells)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(rows.len(), count + 1, "one header plus a bounded data page");
        assert_eq!(rows[0][0].text(), "Repo");
        assert_eq!(rows[0][1].text(), "Crate");
        assert_eq!(rows[1][0].text(), format!("repo_{}", page * 20));
        assert_eq!(rows[1][1].text(), format!("fixture_{}", page * 20));
        assert_eq!(rows[1][2].text(), "Serving · 02020202");
        assert_eq!(rows[0][4].text(), "Start time");
        assert!(rows[1][4].text().ends_with(" ago"));
        assert!(ui.blocks.iter().any(|block| matches!(
            block,
            Block::JobRow { id: Some(_), started_at: Some(timestamp), .. }
                if timestamp.contains("UTC") && !timestamp.ends_with(" ago")
        )));
    }
    for (size, count) in [(20, 20), (50, 50), (100, 60), (200, 60), (500, 60)] {
        ui.activity_page = 2;
        let _ = ui.update(Message::Act(Action::ActivityPageSize(size)));
        assert_eq!(ui.activity_page, 0);
        assert_eq!(ui.activity_page_size, size);
        assert_eq!(
            ui.blocks
                .iter()
                .filter(|b| matches!(b, Block::JobRow { .. }))
                .count(),
            count + 1
        );
    }
    ui.filters.destination = DestinationFilter::Serving;
    ui.rebuild();
    assert!(ui.blocks.iter().any(|b| matches!(b, Block::JobRow { .. })));
    ui.filters.destination = DestinationFilter::Remote;
    ui.rebuild();
    assert_eq!(
        ui.blocks
            .iter()
            .filter(|b| matches!(b, Block::JobRow { .. }))
            .count(),
        1,
        "only the header remains for outgoing remote jobs"
    );
}

#[test]
fn activity_explains_ranked_local_decisions_and_marks_job_intent() {
    let (mut ui, _) = fixture();
    ui.state.tab = Tab::Activity;
    ui.state.snapshot = Some(Box::new(backend::Snapshot {
        repositories: vec![],
        in_farm: true,
        can_invite: false,
        invite_addresses: vec![],
        running: true,
        autostart: Err(crate::backend::StartupUnavailable::DataHome),
        local: Some(crabfarm::proto::Status {
            node_id: crabfarm::proto::NodeId([1; 16]),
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
        counters: vec![
            ("local.RemoteFailed".into(), 1),
            ("local.Incremental".into(), 9),
            ("local.NotEligible".into(), 3),
            ("proc_macro_strict_local".into(), 3),
        ],
        settings: Default::default(),
        cache_path: std::path::absolute("fixture-cache").unwrap(),
        jobs: Some(
            vec![crabfarm::proto::JobActivity {
                job_id: crabfarm::proto::JobId([2; 16]),
                crate_name: "fixture".into(),
                started_unix_ms: 1,
                elapsed_ms: 1,
                destination: Some(crabfarm::proto::JobDestination::Local),
                state: crabfarm::proto::JobState::Succeeded,
                local_reason: Some(crabfarm::proto::LocalReason::Incremental),
                repo_name: None,
            }]
            .into(),
        ),
    }));
    ui.rebuild();
    let text = page_text(&ui);
    assert!(text.contains("[profile.dev] incremental = false"), "{text}");
    assert!(
        text.contains("StrictProcMacro 3 · intentional local work"),
        "{text}"
    );
    assert!(text.contains("RemoteFailed 1 · local retry"), "{text}");
    assert!(!text.contains("NotEligible 3"), "{text}");
    assert!(text.find("Incremental 9").unwrap() < text.find("RemoteFailed 1").unwrap());
    assert!(
        text.contains("Jobs bypassing this node are not recorded"),
        "{text}"
    );
    assert!(ui.blocks.iter().any(|b| matches!(
        b, Block::JobRow { id: Some(_), cells, .. }
        if cells[6].text() == "Incremental · intentional local work"
    )));
}

#[test]
fn diagnostics_default_view_hides_healthy_checks_and_has_one_check_action() {
    use crabfarm::doctor::{Finding, Level};
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Settings;
    ui.settings_section = SettingsSection::MachineSetup;
    ui.state.machine_checks.findings = vec![Finding {
        level: Level::Ok,
        text: "Healthy internal check".into(),
        hint: Some("Verbose internal hint".into()),
        fix: None,
    }];
    ui.rebuild();
    let text = page_text(&ui);
    assert!(!text.contains("Healthy internal check"));
    assert!(!text.contains("Diagnostics"));
    assert!(!ui.blocks.iter().any(|b| matches!(b, Block::Buttons(actions) if actions.iter().any(|(_, a, _)| matches!(a, Action::DiagnosticDetails)))));
    assert!(!text.contains("1 · Install"));
    let checks = ui
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Buttons(actions) => Some(actions),
            _ => None,
        })
        .flatten()
        .filter(|(_, a, _)| matches!(a, Action::CheckMachine))
        .count();
    assert_eq!(checks, 1, "checks must not be repeated on the page");
    assert!(requests.try_recv().is_err());
}

#[test]
fn maintenance_queues_one_operation_and_checks_use_the_selected_repository() {
    let (mut ui, requests) = fixture();
    ui.project = "O:/trusted-repository".into();
    let _ = ui.update(Message::Act(Action::SettingsSection(
        SettingsSection::MachineSetup,
    )));
    let _ = ui.update(Message::Act(Action::CheckMachine));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Diagnostics(None))
    ));
    ui.state.busy = false;
    let _ = ui.update(Message::Act(Action::MaintainMachine));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Maintenance(None))
    ));
    ui.state.busy = false;
    let _ = ui.update(Message::Act(Action::Tab(Tab::Repositories)));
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
    ui.state.repository_checks.checked = true;
    ui.state.routing = Some(Default::default());
    ui.state.repository_checks.maintenance_message = "Checks passed".into();
    let _ = ui.update(Message::Input(
        Input::Project,
        Zeroizing::new("O:/another-repository".into()),
    ));
    assert!(!ui.state.repository_checks.checked);
    assert!(ui.state.routing.is_none());
    assert!(ui.state.repository_checks.maintenance_message.is_empty());
    assert!(requests.try_recv().is_err());
}

#[test]
fn dispatcher_controls_are_visible_only_in_machine_settings() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Settings;
    ui.state.machine_checks.checked = true;
    ui.settings_section = SettingsSection::MachineSetup;
    ui.rebuild();
    assert!(!page_text(&ui).contains("Advanced controls"));
    let dispatcher = ui
        .blocks
        .iter()
        .position(|block| {
            matches!(block,
                Block::Text { content, .. } if content.text() == "Cargo dispatcher"
            )
        })
        .expect("dispatcher controls need a visible section");
    assert!(
        !ui.blocks
            .iter()
            .any(|block| matches!(block, Block::Input(Input::Project, _)))
    );
    let checks = ui
        .blocks
        .iter()
        .position(|block| {
            matches!(block,
                Block::Text { content, .. } if content.text() == "Diagnostics"
            )
        })
        .unwrap();
    assert!(dispatcher < checks);
    for install in [true, false] {
        let (index, enabled) = ui.blocks.iter().enumerate().find_map(|(index, block)| match block {
            Block::Buttons(actions) => actions.iter().find_map(|(_, action, enabled)| {
                matches!(action, Action::Confirm(Confirmation::RouteInstall(value)) if *value == install).then_some((index, *enabled))
            }),
            _ => None,
        }).expect("both dispatcher actions must always be visible");
        assert!(index > dispatcher && index < checks);
        assert!(enabled);
    }
    assert!(requests.try_recv().is_err());
}

#[test]
fn diagnostic_details_expand_without_hiding_dispatcher_controls_or_backend_operations() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Settings;
    ui.state.machine_checks.checked = true;
    ui.settings_section = SettingsSection::MachineSetup;
    ui.rebuild();
    let routing_controls = |ui: &Dashboard| {
        ui.blocks.iter().any(|block| {
            matches!(block, Block::Buttons(actions) if actions.iter().any(|(_, action, _)| matches!(action, Action::Confirm(Confirmation::RouteInstall(_)))))
        })
    };
    assert!(routing_controls(&ui));
    let _ = ui.update(Message::Act(Action::DiagnosticDetails));
    assert!(ui.diagnostic_details);
    assert!(page_text(&ui).contains("Checks use this app's PATH"));
    assert!(!page_text(&ui).contains("Diagnostic details"));
    assert!(routing_controls(&ui));
    let _ = ui.update(Message::Act(Action::DiagnosticDetails));
    assert!(!ui.diagnostic_details);
    assert!(routing_controls(&ui));
    assert!(requests.try_recv().is_err());
}

#[test]
fn local_storage_shows_absolute_location_and_change_action() {
    let (mut ui, _) = fixture();
    ui.state.snapshot = Some(Box::new(snapshot()));
    ui.state.tab = Tab::Settings;
    ui.settings_section = SettingsSection::Cache;
    ui.rebuild();
    let location = ui.state.snapshot.as_ref().unwrap().cache_path.clone();
    assert!(location.is_absolute());
    assert!(page_text(&ui).contains(&format!(
        "Storage folder: {}",
        super::view::display_path(&location)
    )));
    assert!(ui.blocks.iter().any(|block| matches!(block, Block::Buttons(actions) if actions.iter().any(|(_, action, enabled)| matches!(action, Action::ChangeCache) && *enabled))));
}

#[test]
fn cache_change_requires_stopped_node_and_review_before_submission() {
    let (mut ui, requests) = fixture();
    let _ = ui.update(Message::Act(Action::ChangeCache));
    assert_eq!(ui.cache_mode, crabfarm::cache_admin::ChangeMode::Migrate);
    let destination = std::path::absolute("new-cache").unwrap();
    let _ = ui.update(Message::Input(
        Input::CachePath,
        Zeroizing::new(destination.display().to_string()),
    ));
    assert!(!ui.submit_dialog(), "missing status must block migration");
    let mut status = snapshot();
    status.running = true;
    ui.state.snapshot = Some(Box::new(status));
    assert!(!ui.submit_dialog(), "running node must block migration");
    assert!(requests.try_recv().is_err());
    ui.state.snapshot.as_mut().unwrap().running = false;
    let _ = ui.update(Message::Act(Action::CacheMode(
        crabfarm::cache_admin::ChangeMode::Empty,
    )));
    assert!(ui.submit_dialog());
    assert!(matches!(ui.state.dialog, Some(Dialog::ChangeCacheConfirm)));
    assert!(
        requests.try_recv().is_err(),
        "review must not write anything"
    );
    assert!(ui.submit_dialog());
    assert!(
        matches!(requests.try_recv().unwrap(), Request::ChangeCache { path, mode: crabfarm::cache_admin::ChangeMode::Empty } if path == destination)
    );
    assert!(ui.state.busy && ui.state.dialog.is_none());
    assert!(ui.state.message.contains("Keep the node stopped"));
}

#[test]
fn cache_picker_and_rejected_submission_preserve_dialog_input() {
    let (mut ui, requests) = fixture();
    ui.state.snapshot = Some(Box::new(snapshot()));
    let _ = ui.update(Message::Act(Action::ChangeCache));
    let destination = std::path::absolute("picked-cache")
        .unwrap()
        .display()
        .to_string();
    let _ = ui.update(Message::CacheFolder(Some(destination.clone())));
    let _ = ui.update(Message::CacheFolder(None));
    assert_eq!(ui.cache_destination, destination);
    let _ = ui.update(Message::Act(Action::ClearFilters));
    assert!(matches!(ui.state.dialog, Some(Dialog::ChangeCache)));
    assert!(ui.submit_dialog());
    // Fill the transport without a real worker to exercise rejection.
    ui.state.send(Request::Snapshot);
    ui.state.busy = false;
    assert!(!ui.submit_dialog());
    assert!(matches!(ui.state.dialog, Some(Dialog::ChangeCacheConfirm)));
    assert_eq!(ui.cache_destination, destination);
    assert!(matches!(requests.try_recv().unwrap(), Request::Snapshot));
    ui.close_dialog();
    assert!(ui.cache_destination.is_empty());
    assert!(requests.try_recv().is_err());
}

#[test]
fn cache_change_rejects_relative_paths_without_leaving_edit_dialog() {
    let (mut ui, requests) = fixture();
    ui.state.snapshot = Some(Box::new(snapshot()));
    let _ = ui.update(Message::Act(Action::ChangeCache));
    let _ = ui.update(Message::Input(
        Input::CachePath,
        Zeroizing::new("relative/cache".into()),
    ));
    assert!(!ui.submit_dialog());
    assert!(matches!(ui.state.dialog, Some(Dialog::ChangeCache)));
    assert!(ui.state.message.contains("absolute path"));
    assert!(requests.try_recv().is_err());
}

#[test]
fn returning_from_cache_review_keeps_destination_and_mode() {
    let (mut ui, requests) = fixture();
    ui.state.snapshot = Some(Box::new(snapshot()));
    let _ = ui.update(Message::Act(Action::ChangeCache));
    let destination = std::path::absolute("chosen-cache")
        .unwrap()
        .display()
        .to_string();
    let _ = ui.update(Message::CacheFolder(Some(destination.clone())));
    let _ = ui.update(Message::Act(Action::CacheMode(
        crabfarm::cache_admin::ChangeMode::Empty,
    )));
    assert!(ui.submit_dialog());
    let _ = ui.update(Message::Act(Action::EditCache));
    assert!(matches!(ui.state.dialog, Some(Dialog::ChangeCache)));
    assert_eq!(ui.cache_destination, destination);
    assert_eq!(ui.cache_mode, crabfarm::cache_admin::ChangeMode::Empty);
    assert!(requests.try_recv().is_err());
}

#[test]
fn appearance_saves_keep_start_stop_and_restart_available() {
    let appearance_actions = [
        Action::Theme(ThemeChoice::Dark),
        Action::Accent(AccentChoice::Blue),
        #[cfg(windows)]
        Action::MinimizeToTray(true),
    ];
    for appearance in appearance_actions {
        for node_action in [Action::Start, Action::Stop, Action::Restart] {
            let (state, requests, replies) = State::for_test();
            let mut ui = Dashboard::with_state(state, window::Id::unique());
            let mut snapshot = snapshot();
            snapshot.in_farm = true;
            snapshot.running = !matches!(node_action, Action::Start);
            ui.state.snapshot = Some(Box::new(snapshot));
            ui.state.tab = Tab::Settings;
            let _ = ui.update(Message::Act(appearance));
            let _ = ui.update(Message::Tick);
            assert!(matches!(
                requests.try_recv(),
                Ok(Request::SaveAppearance(_))
            ));
            assert!(
                !ui.state.busy,
                "saving appearance must not disable node controls"
            );
            if !matches!(node_action, Action::Start) {
                let _ = ui.update(Message::Act(Action::NodeControl));
                assert!(matches!(ui.state.dialog, Some(Dialog::NodeControl)));
            }
            let _ = ui.update(Message::Act(node_action));
            match node_action {
                Action::Start => assert!(matches!(requests.try_recv(), Ok(Request::Start))),
                Action::Stop => assert!(matches!(requests.try_recv(), Ok(Request::Stop))),
                Action::Restart => assert!(matches!(requests.try_recv(), Ok(Request::Restart))),
                _ => unreachable!(),
            }
            assert!(ui.state.busy);
            replies.send(Ok(backend::Reply::AppearanceSaved)).unwrap();
            let _ = ui.update(Message::Tick);
            assert!(
                ui.state.busy,
                "save reply must not complete the node operation"
            );
            replies.send(Err(crate::state::Failure::Operation)).unwrap();
            let _ = ui.update(Message::Tick);
            assert!(!ui.state.busy);
        }
    }
}

#[test]
fn appearance_explanations_live_on_controls_not_standalone_text() {
    let (mut ui, _) = fixture();
    ui.state.tab = Tab::Settings;
    ui.settings_section = SettingsSection::Appearance;
    ui.rebuild();
    for expected in ["System follows your OS", "Orange is the default"] {
        assert!(ui.blocks.iter().any(|block| matches!(block,
            Block::ButtonsWithTooltip(_, help) if help.contains(expected)
        )));
        assert!(!ui.blocks.iter().any(|block| matches!(block,
            Block::Text { content, .. } if content.text().contains(expected)
        )));
    }
    #[cfg(windows)]
    assert!(ui.blocks.iter().any(|block| matches!(block,
        Block::CheckboxWithTooltip { label: "Minimize to tray", tooltip, .. }
            if tooltip.contains("Off by default") && tooltip.contains("saved for next time")
    )));
}

#[test]
fn appearance_colors_are_grouped_into_compact_rows() {
    let (mut ui, _) = fixture();
    ui.state.tab = Tab::Settings;
    ui.rebuild();
    let rows: Vec<_> = ui
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Buttons(actions) | Block::ButtonsWithTooltip(actions, _)
                if actions
                    .iter()
                    .all(|(_, action, _)| matches!(action, Action::Accent(_)))
                    && !actions.is_empty() =>
            {
                Some(actions)
            }
            _ => None,
        })
        .collect();
    assert!(rows.len() >= 2, "the palette must have multiple rows");
    assert!(rows.iter().all(|row| row.len() <= 4));
    assert_eq!(
        rows.iter().map(|row| row.len()).sum::<usize>(),
        AccentChoice::ALL.len()
    );
}

#[test]
fn accent_selection_updates_the_theme_and_respects_dialog_isolation() {
    let (mut ui, requests) = fixture();
    assert_eq!(ui.state.accent, AccentChoice::Orange);
    ui.state.tab = Tab::Settings;
    ui.rebuild();
    for accent in AccentChoice::ALL {
        assert!(ui.blocks.iter().any(|block| matches!(block,
            Block::ButtonsWithTooltip(actions, _) if actions.iter().any(|(_, action, enabled)|
                *enabled && matches!(action, Action::Accent(choice) if *choice == accent))
        )));
        ui.state.busy = true;
        let _ = ui.update(Message::Act(Action::Accent(accent)));
        assert_eq!(ui.state.accent, accent);
        for (mode, dark) in [(ThemeChoice::Light, false), (ThemeChoice::Dark, true)] {
            ui.state.theme = mode;
            let actual = ui.theme(ui.window).unwrap();
            assert_eq!(actual, style::theme(accent, dark));
        }
        ui.state.theme = ThemeChoice::System;
        #[cfg(not(windows))]
        for mode in [iced::theme::Mode::Light, iced::theme::Mode::Dark] {
            let _ = ui.update(Message::SystemTheme(mode));
            assert_eq!(
                ui.theme(ui.window).unwrap(),
                style::theme(accent, mode == iced::theme::Mode::Dark)
            );
        }
    }
    ui.state.dialog = Some(Dialog::Setup);
    let _ = ui.update(Message::Act(Action::Accent(AccentChoice::Orange)));
    assert_eq!(ui.state.accent, *AccentChoice::ALL.last().unwrap());
    assert!(
        requests.try_recv().is_err(),
        "appearance changes cannot perform node operations"
    );
}

#[test]
#[cfg(windows)]
fn system_appearance_uses_current_windows_app_preference() {
    let (mut ui, requests) = fixture();
    ui.state.accent = AccentChoice::Teal;
    let expected = style::theme(AccentChoice::Teal, system_theme::is_dark());
    assert_eq!(ui.theme(ui.window), Some(expected.clone()));
    for choice in [ThemeChoice::Light, ThemeChoice::Dark] {
        let _ = ui.update(Message::Act(Action::Theme(choice)));
        assert_eq!(
            ui.theme(ui.window),
            Some(style::theme(
                AccentChoice::Teal,
                choice == ThemeChoice::Dark
            ))
        );
        // The OS can change while a manual theme is selected.
        ui.system_dark = !system_theme::is_dark();
        let _ = ui.update(Message::Act(Action::Theme(ThemeChoice::System)));
        assert_eq!(ui.theme(ui.window), Some(expected.clone()));
        assert_eq!(ui.system_dark, system_theme::is_dark());
    }
    assert!(requests.try_recv().is_err());
}

#[test]
#[cfg(windows)]
fn native_theme_notifications_refresh_system_while_inactive_or_busy() {
    let (mut ui, requests) = fixture();
    ui.active = false;
    ui.state.busy = true;
    ui.state.dialog = Some(Dialog::Setup);
    for choice in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark] {
        ui.state.theme = choice;
        ui.system_dark = !system_theme::is_dark();
        let _ = ui.update(Message::SystemThemeChanged);
        assert_eq!(ui.system_dark, system_theme::is_dark());
        let expected_dark = choice.is_dark(system_theme::is_dark());
        assert_eq!(
            ui.theme(ui.window),
            Some(style::theme(AccentChoice::Orange, expected_dark))
        );
        assert!(ui.state.busy && !ui.active);
        assert!(matches!(ui.state.dialog, Some(Dialog::Setup)));
    }
    assert!(requests.try_recv().is_err());
}

#[test]
#[cfg(windows)]
fn focusing_own_window_refreshes_stale_system_appearance() {
    let (mut ui, requests) = fixture();
    let stale = !system_theme::is_dark();
    ui.system_dark = stale;
    ui.active = false;
    let _ = ui.update(Message::Window(
        window::Id::unique(),
        window::Event::Focused,
    ));
    assert_eq!(ui.system_dark, stale);
    assert!(!ui.active);
    let _ = ui.update(Message::Window(ui.window, window::Event::Focused));
    assert_eq!(ui.system_dark, system_theme::is_dark());
    assert!(ui.active);
    assert!(requests.try_recv().is_err());
}

fn assert_apply_enabled(ui: &mut Dashboard, section: SettingsSection, expected: bool) {
    ui.state.tab = Tab::Settings;
    ui.settings_section = section;
    ui.rebuild();
    let enabled = ui.blocks.iter().find_map(|block| match block {
        Block::Buttons(actions) | Block::ButtonsWithTooltip(actions, _) => {
            actions.iter().find_map(|(_, action, enabled)| {
                matches!(action, Action::ApplyCapacity | Action::ApplyCacheSettings)
                    .then_some(*enabled)
            })
        }
        _ => None,
    });
    assert_eq!(enabled, Some(expected));
}

#[test]
fn capacity_apply_requires_changes_and_tracks_reported_values() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    let mut status = snapshot();
    status.settings.slots = 4;
    status.settings.local_slots = 6;
    status.settings.accept_remote_jobs = true;
    ui.state.snapshot = Some(Box::new(status));
    assert_apply_enabled(&mut ui, SettingsSection::Builds, false);
    let _ = ui.update(Message::Act(Action::ApplyCapacity));
    assert!(
        requests.try_recv().is_err(),
        "unchanged capacity must not be sent"
    );

    for (input, value, expected) in [
        (Input::ServingSlots, "8", true),
        (Input::ServingSlots, " 04 ", false),
        (Input::LocalSlots, "3", true),
        (Input::LocalSlots, "0", false),
        (Input::LocalSlots, " 06 ", false),
    ] {
        let _ = ui.update(Message::Input(input, Zeroizing::new(value.into())));
        assert_apply_enabled(&mut ui, SettingsSection::Builds, expected);
    }
    let _ = ui.update(Message::Act(Action::AcceptRemote(false)));
    assert_apply_enabled(&mut ui, SettingsSection::Builds, true);
    assert_apply_enabled(&mut ui, SettingsSection::Cache, false);
    let _ = ui.update(Message::Act(Action::AcceptRemote(true)));
    assert_apply_enabled(&mut ui, SettingsSection::Builds, false);
    let _ = ui.update(Message::Act(Action::AcceptRemote(false)));
    ui.state.busy = true;
    assert_apply_enabled(&mut ui, SettingsSection::Builds, false);
    ui.state.busy = false;
    let _ = ui.update(Message::Act(Action::ApplyCapacity));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Capacity {
            accepting: false,
            ..
        })
    ));
    assert_apply_enabled(&mut ui, SettingsSection::Builds, false);

    // An unchanged snapshot leaves the draft available for retry.
    let old = ui.state.snapshot.as_ref().unwrap().settings.clone();
    let mut status = snapshot();
    status.settings = old;
    replies
        .send(Ok(backend::Reply::Snapshot(Box::new(status))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert_apply_enabled(&mut ui, SettingsSection::Builds, true);
    let mut status = snapshot();
    status.settings = ui.state.snapshot.as_ref().unwrap().settings.clone();
    status.settings.accept_remote_jobs = false;
    replies
        .send(Ok(backend::Reply::Snapshot(Box::new(status))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert_apply_enabled(&mut ui, SettingsSection::Builds, false);
    assert!(ui.accepting.is_none());
}

#[test]
fn coordinator_settings_save_only_after_an_explicit_action() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.state.snapshot = Some(Box::new(snapshot()));
    let _ = ui.update(Message::Act(Action::SettingsSection(
        SettingsSection::Builds,
    )));
    assert!(page_text(&ui).contains("saved setting takes effect on next start"));
    assert!(page_text(&ui).contains("arbitrary code as the node’s OS account"));
    assert!(page_text(&ui).contains("Node stopped"));
    assert!(!page_text(&ui).contains("Restart the node"));
    assert!(!page_text(&ui).contains("Save for next start"));
    let _ = ui.update(Message::Act(Action::ApplyRemoteBuildSettings));
    let _ = ui.update(Message::Act(Action::HostRemoteBuild(true)));
    assert!(requests.try_recv().is_err());
    let _ = ui.update(Message::Act(Action::ApplyRemoteBuildSettings));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::RemoteBuildSettings(true))
    ));

    let mut saved = snapshot();
    saved.settings.remote_build = true;
    replies
        .send(Ok(backend::Reply::Snapshot(Box::new(saved))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(ui.remote_build_settings.is_none());
}

#[test]
fn coordinator_settings_do_not_present_saved_values_as_active_on_older_nodes() {
    let (mut ui, requests) = fixture();
    let mut saved = snapshot();
    saved.running = true;
    saved.settings.remote_build = true;
    saved.local = Some(crabfarm::proto::Status {
        node_id: crabfarm::proto::NodeId([1; 16]),
        node_name: "coordinator".into(),
        host_triple: "host".into(),
        slots_total: 2,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    });
    ui.state.snapshot = Some(Box::new(saved));
    let _ = ui.update(Message::Act(Action::SettingsSection(
        SettingsSection::Builds,
    )));
    assert!(page_text(&ui).contains("Active hosting: unknown"));
    assert!(page_text(&ui).contains("has not confirmed"));
    let _ = ui.update(Message::Act(Action::ApplyRemoteBuildSettings));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::RemoteBuildSettings(true))
    ));
}

#[test]
fn cache_apply_requires_changes_and_tracks_reported_values() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    let mut status = snapshot();
    status.settings.cache = true;
    status.settings.retain_blobs = true;
    status.settings.cache_worktrees = true;
    status.settings.cache_entries_max_gb = 10;
    status.settings.cache_max_gb = 20;
    ui.state.snapshot = Some(Box::new(status));
    assert_apply_enabled(&mut ui, SettingsSection::Cache, false);
    let _ = ui.update(Message::Act(Action::ApplyCacheSettings));
    assert!(
        requests.try_recv().is_err(),
        "unchanged cache policy must not be sent"
    );

    for (input, value, expected) in [
        (Input::CacheResultsLimit, "5", true),
        (Input::CacheResultsLimit, " 010 ", false),
        (Input::CacheInputsLimit, "0", true),
        (Input::CacheInputsLimit, "abc", false),
        (Input::CacheInputsLimit, " 020 ", false),
    ] {
        let _ = ui.update(Message::Input(input, Zeroizing::new(value.into())));
        assert_apply_enabled(&mut ui, SettingsSection::Cache, expected);
    }
    for (change, revert) in [
        (Action::CacheEnabled(false), Action::CacheEnabled(true)),
        (Action::RetainBlobs(false), Action::RetainBlobs(true)),
        (Action::CacheWorktrees(false), Action::CacheWorktrees(true)),
    ] {
        let _ = ui.update(Message::Act(change));
        assert_apply_enabled(&mut ui, SettingsSection::Cache, true);
        assert_apply_enabled(&mut ui, SettingsSection::Builds, false);
        let _ = ui.update(Message::Act(revert));
        assert_apply_enabled(&mut ui, SettingsSection::Cache, false);
    }
    let _ = ui.update(Message::Act(Action::CacheWorktrees(false)));
    ui.state.busy = true;
    assert_apply_enabled(&mut ui, SettingsSection::Cache, false);
    ui.state.busy = false;
    let _ = ui.update(Message::Act(Action::ApplyCacheSettings));
    assert!(
        matches!(requests.try_recv(), Ok(Request::CacheSettings(settings)) if !settings.cache_worktrees)
    );
    assert_apply_enabled(&mut ui, SettingsSection::Cache, false);

    let mut status = snapshot();
    status.settings = ui.state.snapshot.as_ref().unwrap().settings.clone();
    replies
        .send(Ok(backend::Reply::Snapshot(Box::new(status))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert_apply_enabled(&mut ui, SettingsSection::Cache, true);
    let mut status = snapshot();
    status.settings = ui.state.snapshot.as_ref().unwrap().settings.clone();
    status.settings.cache_worktrees = false;
    replies
        .send(Ok(backend::Reply::Snapshot(Box::new(status))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert_apply_enabled(&mut ui, SettingsSection::Cache, false);
    assert!(ui.cache_settings.worktrees.is_none());
}

#[test]
fn capacity_edits_wait_for_apply_and_invalid_local_slots_cannot_be_sent() {
    let (mut ui, requests) = fixture();
    ui.settings_section = SettingsSection::Builds;
    let mut status = snapshot();
    status.settings.slots = 4;
    status.settings.local_slots = 6;
    ui.state.snapshot = Some(Box::new(status));
    let _ = ui.update(Message::Act(Action::Tab(Tab::Settings)));
    let _ = ui.update(Message::Input(
        Input::ServingSlots,
        Zeroizing::new("8".into()),
    ));
    let _ = ui.update(Message::Input(
        Input::LocalSlots,
        Zeroizing::new("3".into()),
    ));
    let _ = ui.update(Message::Act(Action::AcceptRemote(false)));
    assert!(requests.try_recv().is_err());
    assert_eq!(ui.state.snapshot.as_ref().unwrap().settings.slots, 4);
    // Polling must not overwrite a draft.
    ui.rebuild();
    assert_eq!(ui.capacity_values(), Some((8, 3, false)));
    assert!(ui.blocks.iter().any(|block| matches!(
        block,
        Block::Checkbox {
            label: "Accept remote jobs",
            checked: false,
            action: Action::AcceptRemote(true),
            enabled: true
        }
    )));
    let _ = ui.update(Message::Act(Action::ApplyCapacity));
    assert!(matches!(
        requests.try_recv().unwrap(),
        Request::Capacity {
            slots: 8,
            local_slots: 3,
            accepting: false
        }
    ));
    ui.state.busy = false;
    let _ = ui.update(Message::Input(
        Input::LocalSlots,
        Zeroizing::new("0".into()),
    ));
    let _ = ui.update(Message::Act(Action::ApplyCapacity));
    assert!(requests.try_recv().is_err());
    assert!(ui.blocks.iter().any(|block| matches!(block, Block::ButtonsWithTooltip(actions, _) if actions.iter().any(|(_, action, enabled)| matches!(action, Action::ApplyCapacity) && !enabled))));
}

#[test]
fn cache_policy_is_a_draft_until_apply_and_invalid_limits_cannot_be_sent() {
    let (mut ui, requests) = fixture();
    ui.state.snapshot = Some(Box::new(snapshot()));
    let _ = ui.update(Message::Act(Action::SettingsSection(
        SettingsSection::Cache,
    )));
    assert!(
        ui.blocks
            .iter()
            .any(|b| matches!(b, Block::Input(Input::CacheResultsLimit, _)))
    );
    let _ = ui.update(Message::Act(Action::CacheEnabled(false)));
    let _ = ui.update(Message::Act(Action::RetainBlobs(false)));
    let _ = ui.update(Message::Act(Action::CacheWorktrees(false)));
    let _ = ui.update(Message::Input(
        Input::CacheResultsLimit,
        Zeroizing::new("5".into()),
    ));
    let _ = ui.update(Message::Input(
        Input::CacheInputsLimit,
        Zeroizing::new("0".into()),
    ));
    let _ = ui.update(Message::Input(
        Input::CacheMaxAge,
        Zeroizing::new("7".into()),
    ));
    ui.rebuild();
    assert!(requests.try_recv().is_err());
    let _ = ui.update(Message::Act(Action::ApplyCacheSettings));
    assert!(matches!(
        requests.try_recv().unwrap(),
        Request::CacheSettings(crabfarm::settings::CacheSettings {
            cache: false,
            retain_blobs: false,
            cache_worktrees: false,
            cache_entries_max_gb: 5,
            cache_max_gb: 0,
            cache_max_age_days: 7,
        })
    ));
    ui.state.busy = false;
    for invalid in ["-1", "1.5", "abc", "18446744073709551615"] {
        let _ = ui.update(Message::Input(
            Input::CacheResultsLimit,
            Zeroizing::new(invalid.into()),
        ));
        let _ = ui.update(Message::Act(Action::ApplyCacheSettings));
        assert!(requests.try_recv().is_err());
        let _ = ui.update(Message::Act(Action::CacheEnabled(true)));
        assert!(
            ui.blocks.iter().any(|block| matches!(
                block,
                Block::Checkbox {
                    label: "Compile cache",
                    checked: true,
                    action: Action::CacheEnabled(false),
                    enabled: true
                }
            )),
            "invalid numeric limits must not clear a checkbox's draft"
        );
        assert!(ui.cache_settings_values().is_none());
        let _ = ui.update(Message::Act(Action::CacheEnabled(false)));
    }
    ui.state.dialog = Some(Dialog::NodeControl);
    let _ = ui.update(Message::Act(Action::CacheEnabled(true)));
    assert_eq!(
        ui.cache_settings.enabled,
        Some(false),
        "modal must block background cache edits"
    );
}

#[test]
#[cfg(windows)]
fn minimize_to_tray_checkbox_defaults_off_and_changes_while_busy() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.state.tab = Tab::Settings;
    ui.rebuild();
    assert!(!ui.state.minimize_to_tray);
    assert!(ui.blocks.iter().any(|block| matches!(
        block,
        Block::CheckboxWithTooltip {
            label: "Minimize to tray",
            checked: false,
            ..
        }
    )));
    ui.state.send(Request::Snapshot);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    let _ = ui.update(Message::Act(Action::MinimizeToTray(true)));
    assert!(ui.state.minimize_to_tray);
    assert!(ui.blocks.iter().any(|block| matches!(
        block,
        Block::CheckboxWithTooltip {
            label: "Minimize to tray",
            checked: true,
            ..
        }
    )));
    assert!(requests.try_recv().is_err());
    replies
        .send(Ok(backend::Reply::Message("fixture")))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(crate::model::Appearance {
            minimize_to_tray: true,
            ..
        }))
    ));
    let _ = ui.update(Message::Act(Action::MinimizeToTray(false)));
    assert!(!ui.state.minimize_to_tray);
    replies.send(Ok(backend::Reply::AppearanceSaved)).unwrap();
    let _ = ui.update(Message::Tick);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(crate::model::Appearance {
            minimize_to_tray: false,
            ..
        }))
    ));
    ui.state.dialog = Some(Dialog::Setup);
    let _ = ui.update(Message::Act(Action::MinimizeToTray(true)));
    assert!(
        !ui.state.minimize_to_tray,
        "modal background must stay blocked"
    );
}

#[test]
#[cfg(windows)]
fn minimize_to_tray_keeps_node_control_style_across_rebuilds() {
    use iced::advanced::{Layout, Shell, layout, mouse, renderer, widget::Tree};

    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.active = false; // Keep periodic status polling out of the rendering fixture.
    ui.state.tab = Tab::Settings;
    let mut snapshot = snapshot();
    snapshot.in_farm = true;
    snapshot.running = true;
    ui.state.snapshot = Some(Box::new(snapshot));
    ui.rebuild();
    let theme = style::theme(AccentChoice::Orange, false);
    let mut renderer = iced::Renderer::new(iced::Font::default(), iced::Pixels(14.));
    let size = iced::Size::new(1000., 800.);
    let viewport = iced::Rectangle::with_size(size);
    let mut tree = Tree::new(ui.view(ui.window).as_widget());

    let mut draw_control = |ui: &Dashboard, redraw: bool| {
        use iced::advanced::Renderer as _;
        renderer.reset(viewport);
        let mut view = ui.view(ui.window);
        tree.diff(view.as_widget());
        let node = view.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(iced::Size::ZERO, size),
        );
        if redraw {
            view.as_widget_mut().update(
                &mut tree,
                &iced::Event::Window(window::Event::RedrawRequested(std::time::Instant::now())),
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut iced::advanced::clipboard::Null,
                &mut Shell::new(&mut vec![]),
                &viewport,
            );
        }
        view.as_widget().draw(
            &tree,
            &mut renderer,
            &theme,
            &renderer::Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &viewport,
        );
        // The bottom button in the 200px sidebar is Stop/Restart node.
        renderer
            .layers()
            .iter()
            .flat_map(|layer| &layer.quads)
            .filter(|(quad, _)| quad.bounds.x == 14. && quad.bounds.width == 172.)
            .max_by(|a, b| a.0.bounds.y.total_cmp(&b.0.bounds.y))
            .map(|(quad, background)| (quad.bounds, quad.border, *background))
            .expect("node control must be rendered")
    };

    let original = draw_control(&ui, true);
    for enabled in [true, false] {
        let _ = ui.update(Message::Act(Action::MinimizeToTray(enabled)));
        assert_eq!(
            draw_control(&ui, false),
            original,
            "toggle must not dim the node control"
        );
        let _ = ui.update(Message::Tick);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::SaveAppearance(_))
        ));
        assert_eq!(
            draw_control(&ui, false),
            original,
            "saving must not dim the node control"
        );
        replies.send(Ok(backend::Reply::AppearanceSaved)).unwrap();
        let _ = ui.update(Message::Tick);
        assert_eq!(
            draw_control(&ui, false),
            original,
            "save reply must not dim the node control"
        );
    }
    ui.state.busy = true;
    let disabled = draw_control(&ui, true);
    assert_ne!(
        disabled, original,
        "a node operation must still dim the control"
    );
    let _ = ui.update(Message::Act(Action::MinimizeToTray(true)));
    assert_eq!(draw_control(&ui, false), disabled);
}

#[test]
fn startup_settings_offer_confirmed_actions_and_explain_unavailability() {
    let (mut ui, requests) = fixture();
    ui.settings_section = SettingsSection::Startup;
    ui.state.tab = Tab::Settings;
    ui.state.snapshot = Some(Box::new(snapshot()));
    for startup in [
        Ok(false),
        Ok(true),
        Err(backend::StartupUnavailable::DataHome),
        Err(backend::StartupUnavailable::Companion),
        Err(backend::StartupUnavailable::Status),
    ] {
        ui.state.snapshot.as_mut().unwrap().autostart = startup;
        ui.rebuild();
        let actions: Vec<_> = ui
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Checkbox {
                    label,
                    checked,
                    action: Action::Confirm(Confirmation::Startup(on)),
                    enabled,
                } => Some((*label, *checked, *on, *enabled)),
                _ => None,
            })
            .collect();
        match startup {
            Ok(on) => assert_eq!(actions, vec![("Startup at sign-in", on, !on, true)]),
            Err(reason) => {
                assert!(actions.is_empty());
                assert!(page_text(&ui).contains(reason.message()));
            }
        }
    }
    assert!(
        requests.try_recv().is_err(),
        "rendering must not read or change startup"
    );
    for on in [false, true] {
        ui.state.snapshot.as_mut().unwrap().autostart = Ok(on);
        let _ = ui.update(Message::Act(Action::Confirm(Confirmation::Startup(!on))));
        assert!(
            matches!(ui.state.dialog, Some(Dialog::Confirm(Confirmation::Startup(value))) if value == !on)
        );
        assert!(requests.try_recv().is_err());
        let _ = ui.update(Message::Act(Action::CloseDialog));
        assert!(ui.blocks.iter().any(|block| matches!(block,
            Block::Checkbox { label: "Startup at sign-in", checked, .. } if *checked == on
        )));
        let _ = ui.update(Message::Act(Action::Confirm(Confirmation::Startup(!on))));
        let _ = ui.update(Message::Act(Action::Submit));
        assert!(matches!(requests.try_recv(), Ok(Request::Startup(value)) if value == !on));
        assert!(requests.try_recv().is_err());
        ui.state.busy = false;
    }
}

#[test]
fn machines_identifies_farm_host_even_when_node_is_stopped() {
    let (mut ui, _) = fixture();
    let mut status = snapshot();
    status.in_farm = true;
    status.can_invite = true;
    status.settings.node_name = "Garden PC".into();
    ui.state.snapshot = Some(Box::new(status));
    ui.state.tab = Tab::Machines;
    ui.rebuild();
    let text = page_text(&ui);
    assert!(text.contains("Garden PC"));
    assert!(text.contains("Farm owner"));
    assert!(text.contains("Node stopped"));
}

#[test]
fn machines_offer_remote_build_test_without_a_repository() {
    let (mut ui, requests) = fixture();
    let peer = crabfarm::proto::NodeId([7; 16]);
    let mut saved = snapshot();
    saved.peers.push((
        crabfarm::proto::PeerInfo {
            node_id: peer,
            node_name: "Builder".into(),
            addrs: vec![],
            last_seen: 0,
        },
        None,
    ));
    ui.state.snapshot = Some(Box::new(saved));
    ui.state.tab = Tab::Machines;
    ui.rebuild();
    let action = ui
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Buttons(actions) => actions
                .iter()
                .find(|(label, _, _)| *label == "Test Remote Build"),
            _ => None,
        })
        .expect("each peer needs a Remote Build test");
    assert!(!action.2);
    let _ = ui.update(Message::Act(action.1));
    assert!(requests.try_recv().is_err());
}

#[test]
fn machines_routes_both_directions_and_keeps_their_results_separate() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    let id = crabfarm::proto::NodeId([7; 16]);
    let windows = "x86_64-pc-windows-msvc".to_string();
    let mac = "aarch64-apple-darwin".to_string();
    let mut local = crabfarm::proto::Status {
        node_id: crabfarm::proto::NodeId([1; 16]),
        node_name: "Garden PC".into(),
        host_triple: windows.clone(),
        slots_total: 2,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![crabfarm::proto::ToolchainId {
            release: "1.100.0".into(),
            commit_hash: "a".repeat(40),
            commit_date: "2026-11-09".into(),
            host: windows.clone(),
        }],
        targets: vec![vec![windows]],
        accepting: true,
    };
    let mut remote = local.clone();
    remote.node_id = id;
    remote.node_name = "Worker Mac".into();
    remote.host_triple = mac.clone();
    remote.toolchains[0].host = mac.clone();
    remote.targets[0].push(mac.clone());
    let mut status = snapshot();
    status.in_farm = true;
    status.running = true;
    status.local = Some(local.clone());
    status.peers.push((
        crabfarm::proto::PeerInfo {
            node_id: id,
            node_name: remote.node_name.clone(),
            addrs: vec![],
            last_seen: 0,
        },
        Some(remote),
    ));
    status.counters = vec![
        ("farm_host".into(), 0),
        (format!("farm_host.{}", id.to_hex()), 1),
    ];
    ui.state.snapshot = Some(Box::new(status));
    ui.state.tab = Tab::Machines;
    ui.rebuild();
    assert!(page_text(&ui).contains("Farm owner"));
    let enabled = |ui: &Dashboard, reverse| {
        ui.blocks.iter().any(|b| matches!(b, Block::MachineTest(test) if matches!(test.action, Action::MachineTest(peer, direction) if peer == id && direction == reverse) && test.enabled))
    };
    assert!(enabled(&ui, false));
    assert!(!enabled(&ui, true));
    if crabfarm::remote_build::supported_host() {
        let remote = &mut ui.state.snapshot.as_mut().unwrap().peers[0].1;
        remote
            .as_mut()
            .unwrap()
            .host_triple
            .clone_from(&local.host_triple);
        let _ = ui.update(Message::Act(Action::TestRemoteBuild(id)));
        assert!(matches!(requests.try_recv(), Ok(Request::TestRemoteBuild(peer)) if peer == id));
        assert_eq!(ui.state.testing_remote_build, Some(id));
        replies
            .send(Ok(backend::Reply::RemoteBuildTest(id, Ok(()))))
            .unwrap();
        let _ = ui.update(Message::Tick);
        assert_eq!(ui.state.remote_build_tests.get(&id), Some(&Ok(())));
        assert!(ui.state.coordinator_check.is_none());
        ui.state.snapshot.as_mut().unwrap().peers[0]
            .1
            .as_mut()
            .unwrap()
            .host_triple
            .clone_from(&mac);
    }
    local.targets[0].push(mac);
    ui.state.snapshot.as_mut().unwrap().local = Some(local);
    ui.rebuild();
    let _ = ui.update(Message::Act(Action::MachineTest(id, false)));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::MachineTest { peer, reverse: false }) if peer == id
    ));
    assert!(page_text(&ui).contains("Compiling remotely"));
    replies
        .send(Err(crate::state::Failure::MachineTest))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(ui.state.testing_machine.is_none());
    assert_eq!(
        ui.state.message,
        "Could not read the machine test result. Check node status and retry."
    );

    for reverse in [false, true] {
        assert!(enabled(&ui, reverse));
        let _ = ui.update(Message::Act(Action::MachineTest(id, reverse)));
        assert!(
            matches!(requests.try_recv(), Ok(Request::MachineTest { peer, reverse: direction }) if peer == id && direction == reverse)
        );
        assert!(page_text(&ui).contains("Compiling remotely"));
        replies
            .send(Ok(backend::Reply::MachineTest {
                peer: id,
                reverse,
                outcome: if reverse {
                    crabfarm::proto::MachineTestOutcome::NoToolchain
                } else {
                    crabfarm::proto::MachineTestOutcome::Passed
                },
                elapsed_ms: 500,
            }))
            .unwrap();
        let _ = ui.update(Message::Tick);
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        ui.state.busy = false;
        ui.rebuild();
    }
    let text = page_text(&ui);
    assert!(text.contains("This machine → Worker Mac"));
    assert!(text.contains("Worker Mac → this machine"));
    assert!(text.contains("Passed"));
    assert!(text.contains("install the same Rust compiler"));
    ui.state.snapshot.as_mut().unwrap().local = None;
    ui.rebuild();
    assert!(ui.blocks.iter().all(|b| {
        match b {
            Block::MachineTest(test) => !test.enabled,
            _ => true,
        }
    }));
    let _ = ui.update(Message::Act(Action::MachineTest(id, false)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn cache_page_separates_input_and_result_reuse_and_allows_disabling_worktree_sharing() {
    let (mut ui, requests) = fixture();
    let mut snap = snapshot();
    snap.local = Some(crabfarm::proto::Status {
        node_id: crabfarm::proto::NodeId([1; 16]),
        node_name: "fixture".into(),
        host_triple: "x86_64-pc-windows-msvc".into(),
        slots_total: 1,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    });
    ui.state.snapshot = Some(Box::new(snap));
    let _ = ui.update(Message::Act(Action::SettingsSection(
        SettingsSection::Cache,
    )));
    assert!(page_text(&ui).contains("input reuse: unavailable"));
    ui.state.snapshot.as_mut().unwrap().counters = vec![
        ("input_reuse_supported".into(), 1),
        ("input_jobs_started".into(), 3),
        ("input_jobs_reused".into(), 2),
        ("input_bytes_reused".into(), 42),
        ("input_blobs_reused".into(), 2),
    ];
    ui.rebuild();
    let text = page_text(&ui);
    assert!(text.contains("42 B (2 blobs) across 2 of 3"), "{text}");
    assert!(text.contains("Compiled-result reuse"));
    assert!(text.contains("Hits since node restart: 0"));
    assert!(ui.cache_settings_values().unwrap().cache_worktrees);
    let _ = ui.update(Message::Act(Action::CacheWorktrees(false)));
    let _ = ui.update(Message::Act(Action::ApplyCacheSettings));
    assert!(
        matches!(requests.try_recv().unwrap(), Request::CacheSettings(settings) if !settings.cache_worktrees)
    );
    ui.state.busy = false;
    ui.state.snapshot.as_mut().unwrap().local = None;
    ui.rebuild();
    assert!(page_text(&ui).contains("unavailable while the node is stopped"));
}

#[test]
fn machines_can_hide_and_restore_default_farm_diagram_without_a_backend_request() {
    let (mut ui, requests) = fixture();
    let mut status = snapshot();
    status.in_farm = true;
    status.can_invite = true;
    status.settings.node_name = "legion-5-pro".into();
    ui.state.snapshot = Some(Box::new(status));
    ui.state.tab = Tab::Machines;
    ui.rebuild();
    assert!(ui.blocks.iter().any(|b| matches!(b, Block::FarmMap(_))));
    let _ = ui.update(Message::Act(Action::FarmMap));
    assert!(!ui.blocks.iter().any(|b| matches!(b, Block::FarmMap(_))));
    assert!(page_text(&ui).contains("legion-5-pro"));
    let _ = ui.update(Message::Act(Action::FarmMap));
    assert!(ui.blocks.iter().any(|b| matches!(b, Block::FarmMap(_))));
    assert!(requests.try_recv().is_err());
}

#[test]
fn activity_compile_chart_compares_all_destinations_and_combines_large_bands() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Activity;
    let mut snapshot = snapshot();
    snapshot.local = Some(crabfarm::proto::Status {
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
    });
    snapshot.jobs = None;
    snapshot.counters = vec![
        ("remote_ok".into(), 100),
        ("compile_remote_samples".into(), 2),
        ("compile_remote_ms".into(), 2500),
        ("compile_local_samples".into(), 5),
        ("compile_local_ms".into(), 37_500),
        ("compile_remote_source.small.samples".into(), 2),
        ("compile_remote_source.small.ms".into(), 2500),
        ("compile_remote_source.small.bytes".into(), 8192),
        ("compile_local_source.small.samples".into(), 1),
        ("compile_local_source.small.ms".into(), 1500),
        ("compile_local_source.small.bytes".into(), 6144),
        ("compile_local_source.1mib.samples".into(), 1),
        ("compile_local_source.1mib.ms".into(), 6000),
        ("compile_local_source.1mib.bytes".into(), 2 << 20),
        ("compile_serving_samples".into(), 2),
        ("compile_serving_source.medium.samples".into(), 2),
        ("compile_serving_source.medium.ms".into(), 800),
        ("compile_serving_source.medium.bytes".into(), 128 << 10),
        ("compile_local_source.256mib.samples".into(), 1),
        ("compile_local_source.256mib.ms".into(), 10_000),
        ("compile_local_source.256mib.bytes".into(), 1 << 30),
        ("compile_local_source.4gib.samples".into(), 1),
        ("compile_local_source.4gib.ms".into(), 30_000),
        ("compile_local_source.4gib.bytes".into(), 6 << 30),
    ];
    ui.state.snapshot = Some(Box::new(snapshot));
    ui.search = "no matching jobs".into();
    ui.filters.destination = DestinationFilter::Serving;
    ui.rebuild();
    let text = page_text(&ui);
    assert!(text.contains("Serving: compiled on this machine for peers"));
    assert!(text.contains("Under 64 KiB"));
    assert!(text.contains("Remote: 1.25 s/job · 4.0 KiB average · 2 jobs"));
    assert!(text.contains("Local: 1.50 s/job · 6.0 KiB average · 1 job"));
    assert!(text.contains("1 MiB to under 16 MiB"));
    assert!(text.contains("256 MiB+"));
    assert!(text.contains("Serving: 0.40 s/job · 64.0 KiB average · 2 jobs"));
    assert!(text.contains("Local: 20.00 s/job · 3.5 GiB average · 2 jobs"));
    assert!(text.contains("Local: 6.00 s/job · 2.0 MiB average · 1 job"));
    assert!(text.contains("Source size unavailable: 1 local job"));
    assert!(!text.contains("3.00 s/job"));
    ui.state.snapshot.as_mut().unwrap().counters.clear();
    ui.rebuild();
    assert!(page_text(&ui).contains("No successful jobs with measured source size yet."));
    ui.state.snapshot.as_mut().unwrap().local = None;
    ui.rebuild();
    assert!(!page_text(&ui).contains("s/job average"));
    assert!(page_text(&ui).contains("No live counters available."));
    assert!(requests.try_recv().is_err());
}

#[test]
fn builds_settings_offer_strict_macro_policy_with_its_tradeoff() {
    let (mut ui, requests) = fixture();
    ui.state.snapshot = Some(Box::new(snapshot()));
    ui.settings_section = SettingsSection::Builds;
    let mut blocks = Vec::new();
    ui.compose_settings(&mut blocks);
    assert!(blocks.iter().any(
        |block| matches!(block, Block::ButtonsWithTooltip(actions, help)
        if actions.iter().any(|(label, _, enabled)| *label == "Strict" && *enabled)
            && help.contains("Sandbox permits remote proc-macro consumers")
            && help.contains("Strict keeps these consumers local")
            && help.contains("Selecting a policy saves it")
            && help.contains("Cargo freshness and the inner compiler cache still apply"))
    ));
    assert!(
        !blocks
            .iter()
            .any(|block| matches!(block, Block::Text { content, .. }
        if content.text().contains("Strict keeps these consumers local")
            || content.text().contains("Selecting a policy saves it")
            || content.text().contains("Build reports")
            || content.text().contains("Cargo build reports are on by default")))
    );
    assert!(requests.try_recv().is_err());
}

#[test]
fn strict_macro_policy_sends_typed_request_and_respects_busy_state() {
    let (mut ui, requests) = fixture();
    ui.state.snapshot = Some(Box::new(snapshot()));
    let strict = crabfarm::config::ProcMacroPolicy::Strict;
    let _ = ui.update(Message::Act(Action::ProcMacroPolicy(strict)));
    assert!(
        matches!(requests.try_recv().unwrap(), Request::ProcMacroPolicy(policy) if policy == strict)
    );
    let _ = ui.update(Message::Act(Action::ProcMacroPolicy(strict)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn invite_detected_choices_allow_selection_and_manual_address_without_refresh_overwrite() {
    let (mut ui, requests) = fixture();
    let mut status = snapshot();
    status.in_farm = true;
    status.can_invite = true;
    status.invite_addresses = vec!["100.64.0.8:49123".into(), "192.168.1.25:49123".into()];
    ui.state.snapshot = Some(Box::new(status));
    let _ = ui.update(Message::Act(Action::Invite));
    assert_eq!(ui.address, "100.64.0.8:49123");
    assert!(ui.dialog_blocks.iter().any(|block| matches!(
        block, Block::InviteAddresses(addresses) if addresses.len() == 2
    )));
    let _ = ui.update(Message::Act(Action::UseInviteAddress(1)));
    assert_eq!(ui.address, "192.168.1.25:49123");
    assert!(
        requests.try_recv().is_err(),
        "Selecting must not issue a code"
    );
    let _ = ui.update(Message::Input(
        Input::Address,
        Zeroizing::new(" buildbox.tailnet:49123 ".into()),
    ));
    ui.state.snapshot.as_mut().unwrap().invite_addresses = vec!["10.0.0.1:49124".into()];
    ui.rebuild();
    assert_eq!(ui.address, " buildbox.tailnet:49123 ");
    let _ = ui.update(Message::Act(Action::GenerateInvite));
    assert!(
        matches!(requests.try_recv(), Ok(Request::Invite(address)) if address == "buildbox.tailnet:49123")
    );
    let _ = ui.update(Message::Act(Action::CloseDialog));
    ui.state.busy = false;
    let _ = ui.update(Message::Act(Action::Invite));
    assert_eq!(ui.address, "10.0.0.1:49124");
}

#[test]
fn invite_choices_respect_modal_and_busy_guards_and_empty_detection() {
    let (mut ui, requests) = fixture();
    let mut status = snapshot();
    status.in_farm = true;
    status.can_invite = true;
    status.invite_addresses = vec!["192.168.1.25:47070".into()];
    ui.state.snapshot = Some(Box::new(status));
    let _ = ui.update(Message::Act(Action::UseInviteAddress(0)));
    assert!(ui.address.is_empty());
    let _ = ui.update(Message::Act(Action::Invite));
    ui.state.busy = true;
    ui.address = "manual.example:47070".into();
    let _ = ui.update(Message::Act(Action::UseInviteAddress(0)));
    assert_eq!(ui.address, "manual.example:47070");
    ui.state.busy = false;
    let _ = ui.update(Message::Act(Action::UseInviteAddress(999)));
    assert_eq!(ui.address, "manual.example:47070");
    ui.state.snapshot.as_mut().unwrap().invite_addresses.clear();
    ui.rebuild();
    assert!(
        ui.dialog_blocks
            .iter()
            .any(|block| matches!(block, Block::Input(Input::Address, _)))
    );
    assert!(ui.dialog_blocks.iter().any(|block| matches!(
        block, Block::Text { content, .. } if content.text().contains("No usable address detected")
    )));
    assert!(requests.try_recv().is_err());
}

#[test]
fn repeated_launch_wakes_and_restores_an_inactive_window_without_losing_dialog() {
    let home =
        std::env::temp_dir().join(format!("crabfarm-ui-singleton-test-{}", std::process::id()));
    let exe = std::env::current_exe().unwrap();
    let owner = crabfarm::ui::Instance::acquire_or_notify(&home, &exe)
        .unwrap()
        .unwrap();
    let (mut ui, _) = fixture();
    ui.wake.instance = Some(std::sync::Arc::new(owner));
    ui.active = false;
    ui.state.dialog = Some(Dialog::JoinFarm);
    *ui.wake.deadline.lock().unwrap() = None;
    assert!(!ui.wake.due(std::time::Instant::now()));
    assert!(
        crabfarm::ui::Instance::acquire_or_notify(&home, &exe)
            .unwrap()
            .is_none()
    );
    assert!(ui.wake.due(std::time::Instant::now()));
    let _restore = ui.update(Message::Tick);
    assert!(ui.active);
    assert!(matches!(ui.state.dialog, Some(Dialog::JoinFarm)));
    assert!(!ui.wake.instance.as_ref().unwrap().open_requested());
    drop(ui);
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn repeated_launch_checks_the_node_on_the_existing_instance() {
    let home =
        std::env::temp_dir().join(format!("crabfarm-ui-open-node-test-{}", std::process::id()));
    let exe = std::env::current_exe().unwrap();
    let owner = crabfarm::ui::Instance::acquire_or_notify(&home, &exe)
        .unwrap()
        .unwrap();
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.wake.instance = Some(std::sync::Arc::new(owner));
    assert!(
        crabfarm::ui::Instance::acquire_or_notify(&home, &exe)
            .unwrap()
            .is_none()
    );
    let _ = ui.update(Message::Tick);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    let mut stopped = snapshot();
    stopped.in_farm = true;
    replies
        .send(Ok(backend::Reply::Snapshot(Box::new(stopped))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(matches!(requests.try_recv(), Ok(Request::Start)));
    drop(ui);
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn tray_restore_retains_dialog_inputs_and_does_not_control_the_node() {
    let (mut ui, requests) = fixture();
    ui.state.dialog = Some(Dialog::Setup);
    ui.code = Zeroizing::new("retained input".into());
    ui.state.tab = Tab::Machines;
    ui.hidden = true;
    ui.active = false;
    let previous_window = ui.window;
    let task = ui.restore();
    assert!(!ui.hidden);
    assert!(ui.active);
    assert!(matches!(ui.state.dialog, Some(Dialog::Setup)));
    assert_eq!(ui.code.as_str(), "retained input");
    assert!(ui.state.tab == Tab::Machines);
    assert!(task.units() > 0);
    #[cfg(target_os = "linux")]
    assert_ne!(
        ui.window, previous_window,
        "Wayland restores with a new presentation window"
    );
    #[cfg(not(target_os = "linux"))]
    assert_eq!(ui.window, previous_window);
    assert!(requests.try_recv().is_err());
}
#[test]
fn tick_retains_tray_notifications_until_the_adapter_can_be_drained() {
    use std::sync::atomic::Ordering;
    let (mut ui, _) = fixture();
    // Linux can deliver an action while registration is completing, before
    // TrayReady transfers its receiver to the dashboard.
    ui.wake.tray.store(true, Ordering::Release);
    let _ = ui.update(Message::Tick);
    assert!(ui.wake.tray.load(Ordering::Acquire));
}

fn repository_status(registered: bool) -> crabfarm::route::Status {
    crabfarm::route::Status {
        installed: true,
        on_path: true,
        registered,
        coordinator: None,
        remote_capable: true,
        approval: crabfarm::remote_build::Approval::NotApproved,
        bypassed: false,
        common_dir: Some(std::path::absolute("fixture-repository/.git").unwrap()),
    }
}

#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn repository_offers_remote_build_separately_from_wrapper_routing() {
    use crabfarm::{
        proto::{NodeId, PeerInfo},
        remote_build::{CargoProfile, CoordinatorCheck},
    };
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.state.tab = Tab::Repositories;
    ui.project = "fixture-repository".into();
    ui.state.routing = Some(repository_status(true));
    let peer = NodeId([7; 16]);
    let mut saved = snapshot();
    saved.peers.push((
        PeerInfo {
            node_id: peer,
            node_name: "builder".into(),
            addrs: vec![],
            last_seen: 0,
        },
        None,
    ));
    ui.state.snapshot = Some(Box::new(saved));
    ui.rebuild();
    assert!(page_text(&ui).contains("Saved route: Wrapper routing"));
    assert!(page_text(&ui).contains("Selected worktree: not approved"));
    assert!(ui.blocks.iter().any(|block| matches!(block, Block::CoordinatorPicker(peers) if peers.len() == 1 && peers[0].id == peer)));
    assert!(ui.coordinator_peers()[0].label.contains("offline"));
    assert!(!page_text(&ui).contains("Active hosting:"));
    assert!(ui.blocks.iter().any(|block| {
        match block {
            Block::Buttons(actions) => actions
                .iter()
                .any(|(_, action, enabled)| matches!(action, Action::RouteRemote) && !enabled),
            _ => false,
        }
    }));
    let _ = ui.update(Message::Act(Action::SelectCoordinator(peer)));
    assert!(
        matches!(requests.try_recv(), Ok(Request::CheckCoordinator { peer: id, .. }) if id == peer),
        "choosing a coordinator should check it automatically"
    );
    let _ = ui.update(Message::Act(Action::RouteRemote));
    assert!(
        requests.try_recv().is_err(),
        "unchecked coordinator must not be saved"
    );
    replies
        .send(Ok(backend::Reply::CoordinatorChecked {
            peer,
            result: CoordinatorCheck::Unreachable,
        }))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(page_text(&ui).contains("Could not connect to the coordinator"));
    let _ = ui.update(Message::Act(Action::RouteRemote));
    assert!(requests.try_recv().is_err());
    let _ = ui.update(Message::Act(Action::CheckCoordinator));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::CheckCoordinator { .. })
    ));
    replies
        .send(Ok(backend::Reply::CoordinatorChecked {
            peer,
            result: CoordinatorCheck::NotReady(
                CargoProfile::Ephemeral,
                "coordinator refused: coordinator has not opted in: set remote_build = true in its config.toml, or select another peer".into(),
            ),
        }))
        .unwrap();
    let _ = ui.update(Message::Tick);
    let refused_text = page_text(&ui);
    assert!(refused_text.contains("Coordinator did not accept Cargo profile 3 (ephemeral)"));
    assert!(
        refused_text.contains("remote_build = true"),
        "{refused_text}"
    );
    let _ = ui.update(Message::Act(Action::RouteRemote));
    assert!(requests.try_recv().is_err());
    let _ = ui.update(Message::Act(Action::CheckCoordinator));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::CheckCoordinator { .. })
    ));
    replies
        .send(Ok(backend::Reply::CoordinatorChecked {
            peer,
            result: CoordinatorCheck::Ready(CargoProfile::Ephemeral),
        }))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(page_text(&ui).contains("verified Cargo profile 3"));
    // A successful check does not carry over to another peer.
    let other = NodeId([8; 16]);
    ui.state.snapshot.as_mut().unwrap().peers.push((
        PeerInfo {
            node_id: other,
            node_name: "other-builder".into(),
            addrs: vec![],
            last_seen: 0,
        },
        None,
    ));
    let _ = ui.update(Message::Act(Action::SelectCoordinator(other)));
    assert!(
        matches!(requests.try_recv(), Ok(Request::CheckCoordinator { peer: id, .. }) if id == other)
    );
    assert!(!page_text(&ui).contains("verified Cargo profile 3"));
    let _ = ui.update(Message::Act(Action::RouteRemote));
    assert!(requests.try_recv().is_err());

    // Changing worktrees while the check is in flight discards its reply.
    ui.project = "linked-worktree".into();
    ui.state.select_repository(ui.selected_repository());
    replies
        .send(Ok(backend::Reply::CoordinatorChecked {
            peer: other,
            result: CoordinatorCheck::Ready(CargoProfile::Ephemeral),
        }))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(ui.state.coordinator_check.is_none());
    assert!(
        matches!(requests.try_recv(), Ok(Request::RouteStatus(path)) if path.ends_with("linked-worktree"))
    );
    replies
        .send(Ok(backend::Reply::RoutingStatus(repository_status(true))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    let _ = ui.update(Message::Act(Action::SelectCoordinator(peer)));
    assert!(
        matches!(requests.try_recv(), Ok(Request::CheckCoordinator { path, peer: id }) if id == peer && path.ends_with("linked-worktree"))
    );
    replies
        .send(Ok(backend::Reply::CoordinatorChecked {
            peer,
            result: CoordinatorCheck::Ready(CargoProfile::Ephemeral),
        }))
        .unwrap();
    let _ = ui.update(Message::Tick);
    let _ = ui.update(Message::Act(Action::RouteRemote));
    assert!(
        matches!(requests.try_recv(), Ok(Request::RouteRemote { path, peer: id }) if id == peer.to_hex() && path.ends_with("linked-worktree"))
    );
}

#[test]
fn remote_repository_does_not_offer_wrapper_compile_probes() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Repositories;
    let path = std::path::absolute("fixture-repository").unwrap();
    ui.expanded_repository = Some(path.clone());
    let mut saved = snapshot();
    saved.repositories.push(crabfarm::repositories::Repository {
        path,
        enabled: true,
        available: true,
        coordinator: Some("builder".into()),
    });
    ui.state.snapshot = Some(Box::new(saved));
    ui.rebuild();
    assert!(page_text(&ui).contains("compile tests are wrapper-only"));
    assert!(page_text(&ui).contains("Saved coordinator: builder"));
    for demo in [false, true] {
        assert!(ui.blocks.iter().any(|block| matches!(block, Block::Buttons(actions) if actions.iter().any(|(_, action, enabled)|
            matches!(action, Action::Confirm(Confirmation::RepositoryTest(0, is_demo)) if *is_demo == demo) && !enabled))));
        let _ = ui.update(Message::Act(Action::Confirm(Confirmation::RepositoryTest(
            0, demo,
        ))));
        assert!(ui.state.dialog.is_none());
    }
    assert!(requests.try_recv().is_err());
}

#[test]
fn repository_controls_are_visible_contextual_and_stay_in_repository_section() {
    let (mut ui, requests) = fixture();
    ui.state.tab = Tab::Repositories;
    ui.state.repository_checks.checked = true;
    ui.project = "fixture-repository".into();
    for registered in [false, true] {
        for details in [false, true] {
            ui.diagnostic_details = details;
            ui.state.routing = Some(repository_status(registered));
            ui.rebuild();
            let controls: Vec<_> = ui
                .blocks
                .iter()
                .enumerate()
                .flat_map(|(index, block)| match block {
                    Block::Buttons(actions) => actions
                        .iter()
                        .filter_map(move |(_, action, enabled)| {
                            if let Action::RouteEnable(value) = action {
                                Some((index, *value, *enabled))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>(),
                    _ => vec![],
                })
                .collect();
            assert_eq!(controls.len(), 1);
            assert_eq!(controls[0].1, !registered);
            assert!(controls[0].2);
            let repository = ui
                .blocks
                .iter()
                .position(|block| matches!(block, Block::Input(Input::Project, _)))
                .unwrap();
            let checks = ui
                .blocks
                .iter()
                .position(|block| {
                    matches!(
                        block,
                        Block::Text { content, .. } if content.text() == "Saved repositories"
                    )
                })
                .unwrap();
            assert!(controls[0].0 > repository && controls[0].0 < checks);
        }
    }
    assert!(requests.try_recv().is_err());
}

#[test]
fn confirmed_repository_enable_keeps_green_status_without_a_global_notice() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.state.tab = Tab::Repositories;
    ui.project = "fixture-repository".into();
    ui.state.routing = Some(repository_status(false));
    let _ = ui.update(Message::Act(Action::RouteEnable(true)));
    assert!(
        requests.try_recv().is_err(),
        "opening confirmation is read-only"
    );
    assert!(matches!(ui.state.dialog, Some(Dialog::RouteEnable(true))));
    let _ = ui.update(Message::Act(Action::Submit));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::RouteEnable { enabled: true, .. })
    ));
    replies
        .send(Ok(backend::Reply::Route(repository_status(true))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    ui.state.set_message("", std::time::Instant::now());
    let _ = ui.update(Message::Act(Action::SettingsSection(
        SettingsSection::Appearance,
    )));
    let _ = ui.update(Message::Act(Action::Tab(Tab::Repositories)));
    assert!(ui.blocks.iter().any(|block| matches!(block,
        Block::Text { content, success: true, .. } if content.text().contains("Repository route enabled")
    )));
    ui.state.routing = Some(crabfarm::route::Status {
        on_path: false,
        bypassed: true,
        ..repository_status(true)
    });
    ui.rebuild();
    assert!(page_text(&ui).contains("Repository route enabled"));
    assert!(page_text(&ui).contains("registration does not override a routing bypass"));
    let _ = ui.update(Message::Act(Action::RouteEnable(false)));
    assert!(page_text(&ui).contains("Repository route enabled"));
    let _ = ui.update(Message::Act(Action::CloseDialog));
    assert!(
        requests.try_recv().is_err(),
        "cancel must not disable the repository"
    );
    let _ = ui.update(Message::Input(
        Input::Project,
        Zeroizing::new("another-repository".into()),
    ));
    assert!(!page_text(&ui).contains("Repository route enabled"));
}

#[test]
fn repository_controls_require_known_status_and_are_disabled_while_busy() {
    let (mut ui, _) = fixture();
    ui.state.tab = Tab::Repositories;
    ui.project = "fixture-repository".into();
    for status in [None, Some(Default::default())] {
        ui.state.routing = status;
        ui.rebuild();
        assert!(!ui.blocks.iter().any(|block| matches!(block,
            Block::Buttons(actions) if actions.iter().any(|(_, action, _)| matches!(action, Action::RouteEnable(_)))
        )));
    }
    for registered in [false, true] {
        ui.state.routing = Some(repository_status(registered));
        ui.state.busy = true;
        ui.rebuild();
        assert!(ui.blocks.iter().any(|block| matches!(block,
            Block::Buttons(actions) if actions.iter().any(|(_, action, enabled)| matches!(action, Action::RouteEnable(_)) && !enabled)
        )));
    }
}

#[test]
fn repository_routing_warning_follows_repository_coverage_on_status_pages() {
    for tab in [Tab::Overview, Tab::Activity, Tab::Repositories] {
        let (mut ui, _requests) = fixture();
        ui.project = "fixture-repository".into();
        ui.state.tab = tab;
        for registered in [true, false] {
            ui.state.routing = Some(repository_status(registered));
            ui.rebuild();
            assert_eq!(
                page_text(&ui).contains("This repository is not covered by Crabfarm routing"),
                !registered,
                "coverage warning must reflect registration"
            );
        }
    }
}

fn repository_routing_button(ui: &Dashboard) -> Option<(&'static str, Action, bool)> {
    ui.blocks.iter().find_map(|block| match block {
        Block::Buttons(actions) => actions
            .iter()
            .copied()
            .find(|(_, action, _)| matches!(action, Action::EnableRepositoryRouting)),
        _ => None,
    })
}

#[test]
fn repository_routing_action_uses_common_directory_and_refreshed_success_clears_warning() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.project = std::path::absolute("external-worktree")
        .unwrap()
        .display()
        .to_string();
    let status = repository_status(false);
    let common = status.common_dir.clone().unwrap();
    ui.state.routing = Some(status);
    ui.rebuild();
    let (label, action, enabled) = repository_routing_button(&ui).unwrap();
    assert_eq!(label, "Enable repository routing");
    assert!(enabled);
    let _ = ui.update(Message::Act(action));
    assert!(
        matches!(requests.try_recv(), Ok(Request::RouteEnable { path, enabled: true }) if path == common)
    );
    assert!(ui.state.busy && ui.state.enabling_routing);
    let (label, _, enabled) = repository_routing_button(&ui).unwrap();
    assert!(label.contains("Enabling") && !enabled);
    assert!(page_text(&ui).contains("This repository is not covered"));
    let _ = ui.update(Message::Act(action));
    assert!(
        requests.try_recv().is_err(),
        "double click must not queue another mutation"
    );
    replies
        .send(Ok(backend::Reply::Route(repository_status(true))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(!ui.state.busy && !ui.state.enabling_routing);
    assert!(ui.state.routing.as_ref().unwrap().registered);
    assert!(!page_text(&ui).contains("This repository is not covered"));
    assert!(repository_routing_button(&ui).is_none());
    assert!(ui.state.message.contains("all its worktrees"));
}

#[test]
fn failed_repository_enable_keeps_warning_and_offers_retry_with_safe_error() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.project = "selected-repository".into();
    ui.state.routing = Some(repository_status(false));
    ui.rebuild();
    let (_, action, _) = repository_routing_button(&ui).unwrap();
    let _ = ui.update(Message::Act(action));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::RouteEnable { enabled: true, .. })
    ));
    replies
        .send(Err(crate::worker::Failure::RouteEnable))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(page_text(&ui).contains("This repository is not covered"));
    assert!(
        ui.state
            .message
            .contains("Could not update repository routing")
    );
    assert!(ui.state.message.contains("writable"));
    assert!(!ui.state.message.contains("selected-repository"));
    assert!(repository_routing_button(&ui).unwrap().2);
    assert!(!ui.state.busy && !ui.state.enabling_routing);
}

#[test]
fn repository_unknown_status_and_bypass_do_not_claim_missing_registration() {
    let (mut ui, _requests) = fixture();
    ui.project = "selected-repository".into();
    for status in [None, Some(Default::default())] {
        ui.state.routing = status;
        ui.rebuild();
        assert!(!page_text(&ui).contains("This repository is not covered"));
        assert!(repository_routing_button(&ui).is_none());
        assert!(!page_text(&ui).contains("selected-repository"));
    }
    for registered in [true, false] {
        ui.state.routing = Some(crabfarm::route::Status {
            bypassed: true,
            ..repository_status(registered)
        });
        ui.rebuild();
        assert!(page_text(&ui).contains("registration does not override a routing bypass"));
        assert_eq!(repository_routing_button(&ui).is_some(), !registered);
    }
    ui.project.clear();
    ui.state.routing = Some(repository_status(false));
    ui.rebuild();
    assert!(repository_routing_button(&ui).is_none());
}

#[test]
fn changing_or_clearing_the_repository_invalidates_coverage_and_queries_management() {
    let (state, requests, replies) = State::for_test();
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    let path = std::path::absolute("selected-repository").unwrap();
    let _ = ui.update(Message::Folder(Some(path.display().to_string())));
    let _ = ui.update(Message::Tick);
    assert!(matches!(requests.try_recv(), Ok(Request::RouteStatus(selected)) if selected == path));
    assert!(!ui.state.busy);
    replies
        .send(Ok(backend::Reply::RoutingStatus(repository_status(false))))
        .unwrap();
    let _ = ui.update(Message::Tick);
    assert!(page_text(&ui).contains("This repository is not covered"));
    let _ = ui.update(Message::Input(
        Input::Project,
        Zeroizing::new(String::new()),
    ));
    assert!(ui.state.routing.is_none());
    assert!(repository_routing_button(&ui).is_none());
    let _ = ui.update(Message::Tick);
    assert!(requests.try_recv().is_err());
}

#[test]
fn overview_session_groups_counters_and_links_to_activity() {
    let (mut ui, requests) = fixture();
    let mut snapshot = snapshot();
    snapshot.local = Some(crabfarm::proto::Status {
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
    });
    snapshot.counters = vec![
        ("local.RemoteFailed".into(), 2),
        ("local.Incremental".into(), 3),
        ("remote_ok".into(), 10),
        ("remote_failed".into(), 2),
        ("remote_exit_nonzero".into(), 1),
        ("served".into(), 4),
        ("cache_hit_local".into(), 3),
        ("cache_hit_farm".into(), 2),
        ("cache_miss".into(), 6),
    ];
    ui.state.snapshot = Some(Box::new(snapshot));
    ui.rebuild();
    let groups: Vec<_> = ui
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::MachineMetrics(metrics) => Some(
                metrics
                    .iter()
                    .map(|m| (m.label, m.value.as_str()))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(
        groups,
        vec![
            vec![
                ("Local decisions", "5"),
                ("Remote successes", "10"),
                ("Served for peers", "4")
            ],
            vec![("Remote fallbacks", "2"), ("Remote compiler errors", "1")],
            vec![("Cache hits", "5"), ("Cache misses", "6")],
        ]
    );
    assert!(ui.blocks.iter().any(|b| matches!(b, Block::Buttons(actions) if actions.iter().any(|(label, action, enabled)| *label == "View activity" && matches!(action, Action::Tab(Tab::Activity)) && *enabled))));
    let _ = ui.update(Message::Act(Action::Tab(Tab::Activity)));
    assert!(ui.state.tab == Tab::Activity);
    assert!(requests.try_recv().is_err());
}

#[test]
fn overview_activity_link_remains_available_without_a_live_node() {
    let (mut ui, _) = fixture();
    ui.rebuild();
    assert!(page_text(&ui).contains("Metrics are available when the node is connected."));
    assert!(ui.blocks.iter().any(|b| matches!(b, Block::Buttons(actions) if actions.iter().any(|(label, action, enabled)| *label == "View activity" && matches!(action, Action::Tab(Tab::Activity)) && *enabled))));
    assert!(
        !ui.blocks
            .iter()
            .any(|b| matches!(b, Block::MachineMetrics(_)))
    );
}

#[test]
fn activity_refresh_preserves_selection_after_a_page_shift() {
    let (mut state, _, _) = State::for_test();
    state.tab = Tab::Activity;
    let mut saved = snapshot();
    saved.in_farm = true;
    saved.running = true;
    saved.local = Some(crabfarm::proto::Status {
        node_id: crabfarm::proto::NodeId([1; 16]),
        node_name: "fixture".into(),
        host_triple: "fixture".into(),
        slots_total: 1,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    });
    saved.jobs = Some(
        (0..100)
            .map(|i| crabfarm::proto::JobActivity {
                job_id: crabfarm::proto::JobId([i as u8; 16]),
                crate_name: format!("crate_{i}"),
                started_unix_ms: 1,
                elapsed_ms: 1,
                destination: Some(crabfarm::proto::JobDestination::Local),
                state: crabfarm::proto::JobState::Succeeded,
                local_reason: None,
                repo_name: Some(format!("repo_{i}")),
            })
            .collect::<Vec<_>>()
            .into(),
    );
    state.snapshot = Some(Box::new(saved));
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.activity_page_size = 100;
    ui.rebuild();
    let row_index = ui
        .blocks
        .iter()
        .position(|block| {
            matches!(
                block,
                Block::JobRow { id: Some(id), .. }
                    if *id == crabfarm::proto::JobId([98; 16])
            )
        })
        .unwrap();
    let _ = ui.update(Message::Cell(
        row_index,
        1,
        iced::widget::text_editor::Action::SelectAll,
    ));
    std::sync::Arc::make_mut(ui.state.snapshot.as_mut().unwrap().jobs.as_mut().unwrap()).insert(
        0,
        crabfarm::proto::JobActivity {
            job_id: crabfarm::proto::JobId([200; 16]),
            crate_name: "new_crate".into(),
            started_unix_ms: 1,
            elapsed_ms: 1,
            destination: Some(crabfarm::proto::JobDestination::Local),
            state: crabfarm::proto::JobState::Succeeded,
            local_reason: None,
            repo_name: Some("new_repo".into()),
        },
    );
    ui.rebuild();
    let cells = ui
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::JobRow {
                id: Some(id),
                cells,
                ..
            } if *id == crabfarm::proto::JobId([98; 16]) => Some(cells),
            _ => None,
        })
        .unwrap();
    assert_eq!(cells[1].selection().as_deref(), Some("crate_98"));
}

#[test]
fn large_activity_pages_virtualize_rows_while_retaining_the_page() {
    let (mut state, _, _) = State::for_test();
    state.tab = Tab::Activity;
    let mut saved = snapshot();
    saved.in_farm = true;
    saved.running = true;
    saved.local = Some(crabfarm::proto::Status {
        node_id: crabfarm::proto::NodeId([1; 16]),
        node_name: "fixture".into(),
        host_triple: "fixture".into(),
        slots_total: 1,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    });
    saved.jobs = Some(
        (0..500)
            .map(|i| crabfarm::proto::JobActivity {
                job_id: crabfarm::proto::JobId((i as u128).to_le_bytes()),
                crate_name: format!("crate_{i}"),
                started_unix_ms: 1,
                elapsed_ms: 1,
                destination: Some(crabfarm::proto::JobDestination::Local),
                state: crabfarm::proto::JobState::Succeeded,
                local_reason: None,
                repo_name: Some("repo".into()),
            })
            .collect::<Vec<_>>()
            .into(),
    );
    state.snapshot = Some(Box::new(saved));
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    ui.activity_page_size = 500;
    ui.rebuild_page();
    let row_count = |ui: &Dashboard| {
        ui.blocks
            .iter()
            .filter(|block| matches!(block, Block::JobRow { id: Some(_), .. }))
            .count()
    };
    assert!(row_count(&ui) < 100);
    assert!(ui.blocks.iter().any(|block| {
        matches!(block, Block::JobRow { id: Some(id), .. } if *id == crabfarm::proto::JobId([0; 16]))
    }));
    let first_row = ui
        .blocks
        .iter()
        .position(|block| {
            matches!(
                block,
                Block::JobRow { id: Some(id), .. }
                    if *id == crabfarm::proto::JobId([0; 16])
            )
        })
        .unwrap();
    let _ = ui.update(Message::Cell(
        first_row,
        1,
        iced::widget::text_editor::Action::SelectAll,
    ));
    ui.activity_scroll_y = 8_000.;
    ui.rebuild_page();
    assert!(row_count(&ui) < 100);
    assert!(ui.blocks.iter().any(|block| {
        matches!(block, Block::JobRow { id: Some(id), .. } if *id == crabfarm::proto::JobId(220u128.to_le_bytes()))
    }));
    ui.activity_scroll_y = 0.;
    ui.rebuild_page();
    let selected = ui.blocks.iter().find_map(|block| match block {
        Block::JobRow {
            id: Some(id),
            cells,
            ..
        } if *id == crabfarm::proto::JobId([0; 16]) => Some(cells[1].selection()),
        _ => None,
    });
    assert_eq!(selected.flatten().as_deref(), Some("crate_0"));
}
