use super::*;

fn fixture() -> (Updates, mpsc::Sender<Event>) {
    let mut updates = Updates {
        supported: false,
        ..Default::default()
    };
    let (sender, receiver) = mpsc::channel();
    updates.receiver = Some(receiver);
    (updates, sender)
}

#[test]
fn update_outcomes_log_only_fixed_categories() {
    for (event, label) in [
        (
            Event::Checked(Err(anyhow::anyhow!("private error"))),
            "update_check_finished outcome=failed",
        ),
        (
            Event::Installed(Ok(UpdateOutcome::Deferred)),
            "update_install_finished outcome=deferred",
        ),
        (
            Event::Installed(Ok(UpdateOutcome::Installed)),
            "update_install_finished outcome=installed",
        ),
        (
            Event::Installed(Ok(UpdateOutcome::NodeNotReady)),
            "update_install_finished outcome=node_not_ready",
        ),
        (
            Event::Installed(Err(anyhow::anyhow!("private error"))),
            "update_install_finished outcome=failed",
        ),
    ] {
        let (mut updates, sender) = fixture();
        sender.send(event).unwrap();
        let mut events = Vec::new();
        assert!(updates.tick_with_log(|event| events.push(event)));
        assert_eq!(events, [label]);
    }
}

#[test]
fn check_results_and_download_progress_are_distinct_from_installation() {
    let (mut updates, sender) = fixture();
    sender.send(Event::Checked(Ok(None))).unwrap();
    assert!(updates.tick());
    assert!(!updates.busy());
    assert!(!updates.can_install());
    assert!(!updates.restart());
    let (mut updates, sender) = fixture();
    sender
        .send(Event::Progress(UpdateProgress::Downloading {
            received: 25,
            total: Some(100),
        }))
        .unwrap();
    assert!(updates.tick());
    assert!(updates.message().contains("25%"));
    assert!(!updates.restart());
}

#[test]
fn only_successful_automatic_install_requests_a_restart() {
    for success in [false, true] {
        let (mut updates, sender) = fixture();
        updates.installing = true;
        updates.auto_restart = true;
        let result = if success {
            Ok(UpdateOutcome::Installed)
        } else {
            Err(anyhow::anyhow!("private error"))
        };
        sender.send(Event::Installed(result)).unwrap();
        assert!(updates.tick());
        assert!(!updates.busy());
        assert!(!updates.installing());
        assert_eq!(updates.should_auto_restart(), success);
        assert!(!updates.message().contains("private error"));
    }
}

#[test]
fn completed_checks_record_local_time_for_success_and_failure() {
    for result in [Ok(None), Err(anyhow::anyhow!("private error"))] {
        let (mut updates, sender) = fixture();
        assert_eq!(updates.last_checked(), None);
        let before = time::OffsetDateTime::now_utc().unix_timestamp() as u64;
        sender.send(Event::Checked(result)).unwrap();
        assert!(updates.tick());
        let checked = updates.last_checked().expect("completed check timestamp");
        let after = time::OffsetDateTime::now_utc().unix_timestamp() as u64;
        assert!((before..=after).contains(&checked));

        let (state, _requests, _replies) = crate::state::State::for_test();
        let mut ui = super::super::Dashboard::with_state(state, iced::window::Id::unique());
        ui.updates = updates;
        ui.state.tab = super::super::Tab::Settings;
        ui.settings_section = super::super::SettingsSection::Updates;
        ui.rebuild();
        assert!(ui.blocks.iter().any(|block| matches!(block,
            super::super::Block::Text { content, .. } if content.text().starts_with("Last checked: ") && content.text().ends_with(" ago")
        )));
        assert!(!ui.updates.message().is_empty());
        assert!(!ui.updates.message().contains("private error"));
    }
}

#[test]
fn discovering_a_release_does_not_allow_installing_an_unsupported_build() {
    let (mut updates, sender) = fixture();
    sender
        .send(Event::Checked(Ok(Some(Release {
            version: update::Version::parse("99.0.0").unwrap(),
            tag: "v99.0.0".into(),
            assets: vec![],
        }))))
        .unwrap();
    assert!(updates.tick());
    assert!(updates.message().contains("99.0.0"));
    assert!(!updates.can_install());
}

#[test]
fn manual_checks_poll_only_while_the_worker_is_active() {
    let (state, _requests, _replies) = crate::state::State::for_test();
    let mut ui = super::super::Dashboard::with_state(state, iced::window::Id::unique());
    let idle_subscriptions = ui.subscription().units();
    let (updates, sender) = fixture();
    ui.updates = updates;
    assert_eq!(ui.subscription().units(), idle_subscriptions + 1);
    sender.send(Event::Checked(Ok(None))).unwrap();
    let _ = ui.update(super::super::Message::UpdateTick);
    assert_eq!(ui.subscription().units(), idle_subscriptions);
    assert!(ui.updates.last_checked().is_some());
    assert_eq!(ui.updates.message(), "Congrats, you're up to date!");
}

#[test]
fn automatic_install_checkbox_queues_both_preference_values() {
    use super::super::{Action, Block, Dashboard, Message, SettingsSection, Tab};
    use crate::backend::{Reply, Request};
    use crate::model::Appearance;

    let (state, requests, replies) = crate::state::State::for_test();
    let mut ui = Dashboard::with_state(state, iced::window::Id::unique());
    ui.updates.supported = true;
    let _ = ui.update(Message::Act(Action::SettingsSection(
        SettingsSection::Updates,
    )));
    assert!(ui.state.tab == Tab::Settings);

    for enabled in [true, false] {
        let _ = ui.update(Message::Act(Action::AutoInstallUpdate(enabled)));
        assert!(ui.blocks.iter().any(|block| matches!(block,
            Block::Checkbox { checked, action: Action::AutoInstallUpdate(next), .. }
                if *checked == enabled && *next != enabled
        )));
        let _ = ui.update(Message::Tick);
        assert!(matches!(requests.try_recv(),
            Ok(Request::SaveAppearance(Appearance { auto_install_updates, .. }))
                if auto_install_updates == enabled
        ));
        replies.send(Ok(Reply::AppearanceSaved)).unwrap();
        let _ = ui.update(Message::Tick);
    }
}
