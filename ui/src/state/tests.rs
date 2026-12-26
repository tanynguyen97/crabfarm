use super::*;

#[test]
fn focused_activity_poll_is_distinct_from_background_status_poll() {
    for (tab, active, dialog, status_only) in [
        (Tab::Activity, false, None, true),
        (Tab::Overview, true, None, true),
        (Tab::Activity, true, Some(Dialog::Setup), true),
        (Tab::Activity, true, None, false),
    ] {
        let (mut state, requests, _replies) = State::for_test();
        state.tab = tab;
        state.dialog = dialog;
        state.tick_at(active, false, state.last_poll + Duration::from_secs(3));
        let request = requests.try_recv().unwrap();
        assert!(if status_only {
            matches!(request, Request::Snapshot)
        } else {
            matches!(request, Request::ActivitySnapshot)
        });
    }
}

fn snapshot() -> Box<Snapshot> {
    Box::new(Snapshot {
        repositories: vec![],
        in_farm: true,
        can_invite: true,
        invite_addresses: vec![],
        running: false,
        autostart: Err(crate::backend::StartupUnavailable::DataHome),
        local: None,
        peers: vec![],
        counters: vec![],
        jobs: Some(Default::default()),
        settings: Default::default(),
        cache_path: std::path::absolute("fixture-cache").unwrap(),
    })
}

/// Tick once with the Cache page visible, answering the three-second status
/// poll if this tick starts one; a cache scan waits behind an in-flight poll,
/// so a responsive worker reaches it. Returns the first non-poll request the
/// tick produced, leaving it for the caller to assert on.
fn tick_cache_page(
    state: &mut State,
    requests: &std::sync::mpsc::Receiver<Request>,
    replies: &std::sync::mpsc::Sender<WorkerReply>,
    now: Instant,
) -> Option<Request> {
    state.tick_at(true, true, now);
    loop {
        match requests.try_recv() {
            Ok(Request::Snapshot) => {
                replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
                state.tick_at(true, true, now);
            }
            Ok(request) => return Some(request),
            Err(_) => return None,
        }
    }
}

#[test]
fn failed_join_refreshes_membership_without_exposing_backend_errors() {
    let (mut state, requests, replies) = State::for_test();
    state.send(Request::JoinFarm {
        name: "fixture".into(),
        code: "secret".to_string().into(),
    });
    assert!(matches!(requests.try_recv(), Ok(Request::JoinFarm { .. })));
    replies.send(Err(Failure::JoinFarm)).unwrap();
    state.tick(false, false);
    assert!(state.snapshot.is_none());
    assert!(state.message.contains("left-farms"));
    assert!(!state.message.contains("secret"));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
}

#[test]
fn background_poll_keeps_controls_available_and_preserves_queued_action() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.message = "Ready".into();
    state.tick_at(true, false, now + Duration::from_secs(3));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(!state.busy, "automatic refresh must not disable controls");
    assert_eq!(state.message, "Ready");
    assert!(state.try_send(Request::Snapshot));
    assert!(requests.try_recv().is_err(), "refresh should coalesce");
    assert!(state.try_send(Request::Stop));
    assert!(matches!(requests.try_recv(), Ok(Request::Stop)));
    replies.send(Err(Failure::Snapshot)).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(4));
    assert!(state.busy, "poll reply must not complete the queued action");
    replies.send(Err(Failure::Operation)).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(5));
    assert!(!state.busy);
}

#[test]
fn wake_deadlines_continue_when_inactive_stop_while_waiting_and_preserve_invite_expiry() {
    let (mut state, requests, _) = State::for_test();
    assert_eq!(
        state.next_wake(false, false),
        Some(state.last_poll + Duration::from_secs(3))
    );
    assert_eq!(
        state.next_wake(true, false),
        Some(state.last_poll + Duration::from_secs(3))
    );
    assert!(!state.tick_at(true, false, state.last_poll + Duration::from_secs(3)));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert_eq!(
        state.next_wake(true, false),
        None,
        "worker replies must wake the UI instead of idle polling"
    );
    let expiry = Instant::now() + Duration::from_secs(600);
    state.invite_expires = Some(expiry);
    assert_eq!(state.next_wake(false, false), Some(expiry));
}

#[test]
fn polling_continues_when_unfocused_and_is_rate_limited_and_serialized() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    assert!(!state.tick_at(true, false, now + Duration::from_secs(2)));
    assert!(!state.tick_at(false, false, now + Duration::from_secs(3)));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(!state.busy);
    assert!(!state.tick_at(true, false, now + Duration::from_secs(4)));
    assert!(requests.try_recv().is_err());
    replies.send(Err(Failure::Snapshot)).unwrap();
    assert!(state.tick_at(true, false, now + Duration::from_secs(5)));
    assert!(!state.busy);
    assert!(requests.try_recv().is_err());
    assert!(!state.tick_at(true, false, now + Duration::from_secs(8)));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
}

#[test]
fn invite_expiry_clears_secret_and_reveal_even_while_inactive() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.dialog = Some(Dialog::Invite);
    assert!(state.try_send(Request::Invite("fixture:47070".into())));
    assert!(matches!(requests.try_recv(), Ok(Request::Invite(_))));
    replies
        .send(Ok(Reply::Invite("fixture-code".to_string().into())))
        .unwrap();
    assert!(state.tick_at(false, false, now));
    state.reveal = true;
    assert!(!state.tick_at(false, false, now + Duration::from_secs(599)));
    assert!(!state.invite.is_empty());
    assert!(state.tick_at(false, false, now + Duration::from_secs(600)));
    assert!(state.invite.is_empty());
    assert!(!state.reveal);
    assert!(state.invite_expires.is_none());
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn completed_mutation_refreshes_snapshot_once() {
    let (mut state, requests, replies) = State::for_test();
    assert!(state.try_send(Request::ClearCache));
    assert!(matches!(requests.try_recv(), Ok(Request::ClearCache)));
    replies.send(Ok(Reply::Done("Fixture complete."))).unwrap();
    assert!(state.tick(false, false));
    assert_eq!(state.message, "Fixture complete.");
    assert!(state.busy);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn worker_exit_releases_busy_state_and_stops_polling() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.send(Request::Diagnostics(None));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Diagnostics(None))
    ));
    drop(replies);
    assert!(state.tick_at(true, false, now));
    assert!(!state.busy);
    assert!(!state.message.is_empty());
    assert!(!state.tick_at(true, false, now + Duration::from_secs(10)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn worker_exit_during_silent_poll_clears_readiness_and_stops_polling() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    assert!(!state.tick_at(true, false, now + Duration::from_secs(3)));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(!state.busy);
    drop(replies);
    assert!(state.tick_at(true, false, now + Duration::from_secs(4)));
    assert!(!state.background_poll);
    assert!(!state.worker_available);
    assert!(!state.message.is_empty());
    assert!(!state.tick_at(true, false, now + Duration::from_secs(10)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn full_queue_reports_rejection_without_marking_busy() {
    let (mut state, _requests, _replies) = State::for_test();
    assert!(state.worker.try_send(Request::Snapshot).is_ok());
    assert!(!state.try_send(Request::Cache));
    assert!(!state.busy);
    assert!(!state.message.is_empty());
}

#[test]
fn cache_page_measures_once_then_refreshes_on_a_fixed_cadence() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    assert!(matches!(
        tick_cache_page(&mut state, &requests, &replies, now),
        Some(Request::Cache)
    ));
    assert!(
        !state.busy,
        "automatic cache scans must not disable controls"
    );
    replies
        .send(Ok(Reply::Cache(crabfarm::ccache::DiskUsage {
            entries: 5,
            blobs: 9,
            bytes: 4096,
        })))
        .unwrap();
    let measured = now + Duration::from_secs(1);
    assert!(tick_cache_page(&mut state, &requests, &replies, measured).is_none());
    assert_eq!(state.cache.map(|u| u.entries), Some(5));
    assert!(
        tick_cache_page(
            &mut state,
            &requests,
            &replies,
            measured + CACHE_REFRESH - Duration::from_secs(1)
        )
        .is_none(),
        "measured cache is not rescanned early"
    );
    assert!(matches!(
        tick_cache_page(&mut state, &requests, &replies, measured + CACHE_REFRESH),
        Some(Request::Cache)
    ));
    assert!(!state.busy);
}

#[test]
fn cache_scan_stays_idle_when_the_page_is_hidden_or_unfocused() {
    let (mut state, requests, _replies) = State::for_test();
    let now = state.last_poll;
    state.tick_at(false, true, now);
    state.tick_at(true, false, now + Duration::from_secs(1));
    assert!(requests.try_recv().is_err());
}

#[test]
fn cleared_cache_is_reported_without_another_measurement_request() {
    let (mut state, requests, replies) = State::for_test();
    assert!(state.try_send(Request::ClearCache));
    assert!(matches!(requests.try_recv(), Ok(Request::ClearCache)));
    replies
        .send(Ok(Reply::Cleared(crabfarm::ccache::DiskUsage::default())))
        .unwrap();
    assert!(state.tick(false, false));
    assert_eq!(state.cache, Some(crabfarm::ccache::DiskUsage::default()));
    assert_eq!(state.message, "Local compile cache cleared.");
}

#[test]
fn failed_silent_cache_scan_keeps_the_status_message_and_retries_later() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.message = "Ready".into();
    assert!(matches!(
        tick_cache_page(&mut state, &requests, &replies, now),
        Some(Request::Cache)
    ));
    assert!(!state.busy);
    replies.send(Err(Failure::Operation)).unwrap();
    let failed_at = now + Duration::from_secs(1);
    assert!(tick_cache_page(&mut state, &requests, &replies, failed_at).is_none());
    assert_eq!(
        state.message, "Ready",
        "silent scan must not surface errors"
    );
    assert!(matches!(
        tick_cache_page(&mut state, &requests, &replies, failed_at + CACHE_REFRESH),
        Some(Request::Cache)
    ));
}

#[test]
fn maintenance_completion_retains_report_and_refreshes_snapshot_once() {
    let (mut state, requests, replies) = State::for_test();
    state.send(Request::Maintenance(None));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Maintenance(None))
    ));
    replies
        .send(Ok(Reply::Maintenance(crabfarm::doctor::Maintenance {
            findings: vec![],
            routing: Some(Default::default()),
            repaired: 2,
            failed: 1,
            blocked: false,
        })))
        .unwrap();
    assert!(state.tick(false, false));
    assert!(state.machine_checks.checked && state.routing.is_none());
    assert!(
        state
            .machine_checks
            .maintenance_message
            .contains("2 fixes applied")
    );
    assert!(
        state
            .machine_checks
            .maintenance_message
            .contains("1 repairs failed")
    );
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn maintenance_failure_clears_stale_success_and_running_message() {
    let (mut state, requests, replies) = State::for_test();
    state.machine_checks.checked = true;
    state.send(Request::Maintenance(None));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Maintenance(None))
    ));
    state.machine_checks.maintenance_message = "Running maintenance…".into();
    replies.send(Err(Failure::Maintenance)).unwrap();
    assert!(state.tick(false, false));
    assert!(!state.busy && !state.machine_checks.checked);
    assert!(
        state
            .machine_checks
            .maintenance_message
            .contains("Could not finish")
    );
}

#[test]
fn blocked_maintenance_preserves_checks_and_reports_no_changes_without_refresh() {
    let (mut state, requests, replies) = State::for_test();
    state.send(Request::Maintenance(None));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Maintenance(None))
    ));
    replies
        .send(Ok(Reply::Maintenance(crabfarm::doctor::Maintenance {
            findings: vec![crabfarm::doctor::Finding {
                level: crabfarm::doctor::Level::Warn,
                text: "The `crabfarm` on PATH is another install: release (this one is dev)."
                    .into(),
                hint: Some("Choose an install and restart the app.".into()),
                fix: None,
                can_align_user_path: false,
            }],
            routing: Some(Default::default()),
            repaired: 0,
            failed: 0,
            blocked: true,
        })))
        .unwrap();
    assert!(state.tick(false, false));
    assert!(!state.busy);
    assert!(state.machine_checks.checked && state.routing.is_none());
    assert_eq!(state.machine_checks.findings.len(), 1);
    assert!(
        state
            .machine_checks
            .maintenance_message
            .contains("Maintenance stopped")
    );
    assert!(
        state
            .machine_checks
            .maintenance_message
            .contains("no changes made")
    );
    assert!(
        !state
            .machine_checks
            .maintenance_message
            .contains("complete")
    );
    assert!(requests.try_recv().is_err());
}

#[test]
fn cache_location_failure_is_actionable_without_exposing_raw_errors() {
    let (mut state, requests, replies) = State::for_test();
    state.snapshot = Some(snapshot());
    assert!(state.try_send(Request::ChangeCache {
        path: std::path::absolute("new-cache").unwrap(),
        mode: crabfarm::cache_admin::ChangeMode::Migrate,
    }));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::ChangeCache { .. })
    ));
    replies.send(Err(Failure::CacheLocation)).unwrap();
    assert!(state.tick(false, false));
    assert!(!state.busy);
    assert!(state.message.contains("empty, writable folder"));
    assert!(state.message.contains("unchanged"));
    assert!(state.snapshot.is_some());
}

#[test]
fn appearance_changes_wait_for_work_and_save_the_latest_selection() {
    let (mut state, requests, replies) = State::for_test();
    state.send(Request::Snapshot);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    state.accent = AccentChoice::Blue;
    state.appearance_changed();
    state.accent = AccentChoice::Teal;
    state.appearance_changed();
    state.tick(false, false);
    assert!(requests.try_recv().is_err());
    replies.send(Ok(Reply::Message("fixture"))).unwrap();
    state.tick(false, false);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(Appearance {
            accent: AccentChoice::Teal,
            ..
        }))
    ));
    replies.send(Err(Failure::SaveAppearance)).unwrap();
    state.tick(false, false);
    assert_eq!(state.accent, AccentChoice::Teal);
    assert!(state.message.contains("could not be saved"));
    assert!(
        requests.try_recv().is_err(),
        "a failed save must not retry forever"
    );
}

#[test]
fn appearance_saves_coalesce_without_delaying_status_or_cache_refresh() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.appearance_changed();
    state.tick_at(false, false, now);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(_))
    ));
    state.accent = AccentChoice::Blue;
    state.appearance_changed();
    state.accent = AccentChoice::Teal;
    state.appearance_changed();
    state.tick_at(true, true, now + Duration::from_secs(3));
    assert!(
        requests.try_recv().is_err(),
        "refreshes must wait for the save reply"
    );
    assert_eq!(
        state.next_wake(true, true),
        None,
        "wait for the worker wake signal"
    );
    replies.send(Ok(Reply::AppearanceSaved)).unwrap();
    state.tick_at(true, true, now + Duration::from_secs(3));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(Appearance {
            accent: AccentChoice::Teal,
            ..
        }))
    ));
    assert!(!state.busy, "coalesced saves must keep controls available");
    assert_eq!(state.next_wake(true, true), None);
    replies.send(Ok(Reply::AppearanceSaved)).unwrap();
    state.tick_at(true, true, now + Duration::from_secs(4));
    assert!(
        matches!(requests.try_recv(), Ok(Request::Snapshot)),
        "saves must not reset the status poll deadline"
    );
    assert!(requests.try_recv().is_err());
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick_at(true, true, now + Duration::from_secs(4));
    assert!(matches!(requests.try_recv(), Ok(Request::Cache)));
    assert!(!state.busy);
}

#[test]
fn failed_appearance_save_does_not_complete_a_queued_node_operation() {
    let (mut state, requests, replies) = State::for_test();
    state.appearance_changed();
    state.tick(false, false);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(_))
    ));
    assert!(state.try_send(Request::Stop));
    assert!(matches!(requests.try_recv(), Ok(Request::Stop)));
    replies.send(Err(Failure::SaveAppearance)).unwrap();
    state.tick(false, false);
    assert!(state.busy);
    assert!(state.message.contains("could not be saved"));
    replies.send(Ok(Reply::Message("Node stopped."))).unwrap();
    state.tick(false, false);
    assert!(!state.busy);
    assert_eq!(state.message, "Node stopped.");
}

#[test]
fn worker_exit_during_appearance_save_clears_readiness_and_stops_wakes() {
    let (mut state, requests, replies) = State::for_test();
    state.snapshot = Some(snapshot());
    state.appearance_changed();
    state.tick(false, false);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(_))
    ));
    assert!(!state.busy);
    drop(replies);
    assert!(state.tick(false, false));
    assert!(state.snapshot.is_none());
    assert!(state.message.contains("worker stopped"));
    state.tick_at(false, false, state.last_poll + Duration::from_secs(16));
    assert_eq!(state.next_wake(true, true), None);
}

#[test]
fn saved_minimize_preference_loads_and_survives_appearance_changes() {
    let (worker, requests, replies) = Worker::for_test();
    let mut state = State::new(worker);
    assert!(!state.minimize_to_tray);
    assert!(matches!(requests.try_recv(), Ok(Request::LoadAppearance)));
    replies
        .send(Ok(Reply::Appearance(Appearance {
            theme: ThemeChoice::Dark,
            accent: AccentChoice::Blue,
            minimize_to_tray: true,
            auto_install_updates: true,
        })))
        .unwrap();
    state.tick(false, false);
    assert!(state.minimize_to_tray);
    assert!(state.auto_install_updates);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Message("fixture"))).unwrap();
    state.tick(false, false);
    state.accent = AccentChoice::Teal;
    state.appearance_changed();
    state.tick(false, false);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(Appearance {
            theme: ThemeChoice::Dark,
            accent: AccentChoice::Teal,
            minimize_to_tray: true,
            auto_install_updates: true,
        }))
    ));
}

#[test]
fn an_appearance_change_keeps_the_saved_automatic_update_choice() {
    let (mut state, requests, replies) = State::for_test();
    assert!(!state.auto_install_updates);
    state.accent = AccentChoice::Teal;
    state.appearance_changed();
    state.tick(false, false);
    let saved = matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(Appearance {
            accent: AccentChoice::Teal,
            auto_install_updates: false,
            ..
        }))
    );
    assert!(saved, "the first save must keep automatic install off");
    replies.send(Ok(Reply::AppearanceSaved)).unwrap();
    state.tick(false, false);
    state.set_auto_install_updates(true);
    state.appearance_changed();
    state.tick(false, false);
    let saved = matches!(
        requests.try_recv(),
        Ok(Request::SaveAppearance(Appearance {
            accent: AccentChoice::Teal,
            auto_install_updates: true,
            ..
        }))
    );
    assert!(saved, "a later appearance change must not clear the opt-in");
}

#[test]
fn status_notices_expire_while_inactive_without_refresh_extending_them() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.send(Request::Restart);
    assert!(matches!(requests.try_recv(), Ok(Request::Restart)));
    replies
        .send(Ok(Reply::Done("Node restart requested.")))
        .unwrap();
    state.tick_at(false, false, now);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(2));
    assert!(!state.message.is_empty());
    assert_eq!(
        state.next_wake(false, false),
        Some(now + Duration::from_secs(5))
    );
    assert!(!state.tick_at(false, false, now + Duration::from_secs(7)));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert_eq!(
        state.next_wake(false, false),
        Some(now + Duration::from_secs(8))
    );
    assert!(state.tick_at(false, false, now + Duration::from_secs(8)));
    assert!(state.message.is_empty());
    assert_eq!(state.next_wake(false, false), None);
}

#[test]
fn replacement_status_gets_its_own_reading_window() {
    let (mut state, _requests, replies) = State::for_test();
    let now = state.last_poll;
    replies.send(Ok(Reply::Message("First notice"))).unwrap();
    state.tick_at(false, false, now);
    replies.send(Ok(Reply::Message("Second notice"))).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(7));
    assert!(!state.tick_at(false, false, now + Duration::from_secs(8)));
    assert_eq!(state.message, "Second notice");
    assert!(state.tick_at(false, false, now + Duration::from_secs(15)));
    assert!(state.message.is_empty());
}

#[test]
fn status_errors_have_a_longer_reading_window_and_expire_without_a_worker() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.send(Request::Stop);
    assert!(matches!(requests.try_recv(), Ok(Request::Stop)));
    drop(replies);
    assert!(state.tick_at(false, false, now));
    assert!(!state.message.is_empty());
    assert!(!state.tick_at(false, false, now + Duration::from_secs(14)));
    assert!(state.tick_at(false, false, now + Duration::from_secs(15)));
    assert!(state.message.is_empty());
    assert_eq!(state.next_wake(false, false), None);
}

#[test]
fn dispatcher_lock_failure_shows_actionable_safe_message() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.send(Request::RouteInstall(true));
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::RouteInstall(true))
    ));
    let message = "Windows could not replace the Cargo dispatcher. Wait for running Cargo commands to finish, then retry.";
    replies
        .send(Ok(Reply::RouteDispatcherBlocked(message.into())))
        .unwrap();
    state.tick_at(false, false, now);
    assert_eq!(state.dispatcher_message, message);
    assert_eq!(state.message, message);
    assert!(!state.busy);
}

#[test]
fn every_status_reply_and_error_has_an_expiry() {
    let notices = [
        Reply::Route(Default::default()),
        Reply::RouteMessage("Routing changed".into()),
        Reply::Cleared(Default::default()),
        Reply::Message("Folder opened"),
        Reply::Done("Configuration saved"),
        Reply::Maintenance(crabfarm::doctor::Maintenance {
            findings: vec![],
            routing: None,
            repaired: 0,
            failed: 0,
            blocked: false,
        }),
    ];
    for reply in notices {
        let (mut state, _requests, replies) = State::for_test();
        let now = state.last_poll;
        replies.send(Ok(reply)).unwrap();
        state.tick_at(false, false, now);
        assert!(!state.message.is_empty());
        assert!(state.tick_at(false, false, now + Duration::from_secs(8)));
        assert!(state.message.is_empty());
    }
    for failure in [
        Failure::Operation,
        Failure::MachineTest,
        Failure::Snapshot,
        Failure::SaveAppearance,
        Failure::CacheLocation,
        Failure::Maintenance,
        Failure::Diagnostics,
        Failure::JoinFarm,
    ] {
        let (mut state, _requests, replies) = State::for_test();
        let now = state.last_poll;
        replies.send(Err(failure)).unwrap();
        state.tick_at(false, false, now);
        assert!(!state.message.is_empty());
        assert!(state.tick_at(false, false, now + Duration::from_secs(15)));
        assert!(state.message.is_empty());
    }
}

#[test]
fn failed_background_status_poll_does_not_replace_a_notice() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    replies.send(Ok(Reply::Message("Node stopped."))).unwrap();
    state.tick_at(false, false, now);
    state.tick_at(true, false, now + Duration::from_secs(3));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Err(Failure::Snapshot)).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(4));
    assert_eq!(state.message, "Node stopped.");
    assert!(state.tick_at(false, false, now + Duration::from_secs(8)));
    assert!(state.message.is_empty());
}

#[test]
fn initial_stopped_farm_snapshot_requests_one_node_start() {
    let (worker, requests, replies) = Worker::for_test();
    let mut state = State::new(worker);
    assert!(matches!(requests.try_recv(), Ok(Request::LoadAppearance)));
    replies.send(Err(Failure::LoadAppearance)).unwrap();
    state.tick(false, false);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick(false, false);
    assert!(matches!(requests.try_recv(), Ok(Request::Start)));

    replies
        .send(Ok(Reply::NodeStarting { restart: false }))
        .unwrap();
    state.tick(false, false);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick(false, false);
    assert!(requests.try_recv().is_err());

    // The launch check is one-shot, so a later stopped snapshot does not
    // repeatedly restart a node the user stopped.
    state.send(Request::Snapshot);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick(false, false);
    assert!(requests.try_recv().is_err());
}

#[test]
fn ui_open_check_skips_running_and_unconfigured_nodes() {
    for (in_farm, running) in [(false, false), (true, true), (false, true)] {
        let (worker, requests, replies) = Worker::for_test();
        let mut state = State::new(worker);
        assert!(matches!(requests.try_recv(), Ok(Request::LoadAppearance)));
        replies.send(Err(Failure::LoadAppearance)).unwrap();
        state.tick(false, false);
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        let mut observed = snapshot();
        observed.in_farm = in_farm;
        observed.running = running;
        replies.send(Ok(Reply::Snapshot(observed))).unwrap();
        state.tick(false, false);
        assert!(requests.try_recv().is_err());
        assert!(!state.auto_start_node);
    }
}

#[test]
fn reopening_checks_again_and_explicit_stop_cancels_pending_open_check() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.ui_opened();
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick_at(false, false, now);
    assert!(matches!(requests.try_recv(), Ok(Request::Start)));
    replies.send(Err(Failure::Operation)).unwrap();
    state.tick_at(false, false, now);
    assert!(!state.message.is_empty());

    // When a background poll and an explicit stop overlap, the stale poll
    // must not restart the node after the user's choice.
    state.tick_at(false, false, now + Duration::from_secs(3));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    state.ui_opened();
    assert!(state.try_send(Request::Stop));
    assert!(matches!(requests.try_recv(), Ok(Request::Stop)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(4));
    assert!(requests.try_recv().is_err());
    replies.send(Ok(Reply::Done("Node stopped."))).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(5));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(6));
    assert!(requests.try_recv().is_err());
}

#[test]
fn node_status_confirms_start_and_restart_then_expires_the_completion_notice() {
    for restart in [false, true] {
        let (mut state, requests, replies) = State::for_test();
        let now = state.last_poll;
        replies.send(Ok(Reply::NodeStarting { restart })).unwrap();
        state.tick_at(false, false, now);
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        let mut live = snapshot();
        live.running = true;
        // A running process alone is not proof that authenticated IPC is ready.
        replies.send(Ok(Reply::Snapshot(live))).unwrap();
        state.tick_at(false, false, now + Duration::from_secs(1));
        assert!(state.message.contains("requested"));
        let mut live = snapshot();
        live.running = true;
        live.local = Some(crabfarm::proto::Status {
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
        replies.send(Ok(Reply::Snapshot(live))).unwrap();
        state.tick_at(false, false, now + Duration::from_secs(2));
        assert_eq!(
            state.message,
            if restart {
                "Node restarted."
            } else {
                "Node started."
            }
        );
        state.tick_at(false, false, now + Duration::from_secs(9));
        assert!(!state.message.is_empty());
        state.tick_at(false, false, now + Duration::from_secs(10));
        assert!(state.message.is_empty());
    }
}

#[test]
fn unconfirmed_node_start_times_out_then_expires_its_warning() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    replies
        .send(Ok(Reply::NodeStarting { restart: true }))
        .unwrap();
    state.tick_at(false, false, now);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(1));
    assert!(state.tick_at(false, false, now + crabfarm::daemon::START_CONFIRM_TIMEOUT));
    assert!(state.message.contains("not confirmed"));
    assert!(state.tick_at(
        false,
        false,
        now + crabfarm::daemon::START_CONFIRM_TIMEOUT + Duration::from_secs(15)
    ));
    assert!(state.message.is_empty());
}

#[test]
fn failed_initial_node_status_keeps_waiting_for_start_confirmation() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    replies
        .send(Ok(Reply::NodeStarting { restart: true }))
        .unwrap();
    state.tick_at(false, false, now);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Err(Failure::Snapshot)).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(1));
    assert_eq!(state.message, "Node restart requested.");
    assert_eq!(
        state.next_wake(false, false),
        Some(now + Duration::from_secs(4))
    );
    state.tick_at(false, false, now + Duration::from_secs(4));
    assert!(
        matches!(requests.try_recv(), Ok(Request::Snapshot)),
        "pending startup must still check readiness while the window is hidden"
    );
}

#[test]
fn startup_completion_updates_displayed_status_before_the_full_refresh() {
    for enabled in [false, true] {
        let (mut state, requests, replies) = State::for_test();
        let mut old = snapshot();
        old.autostart = Ok(!enabled);
        state.snapshot = Some(old);
        assert!(state.try_send(Request::Startup(enabled)));
        assert!(matches!(requests.try_recv(), Ok(Request::Startup(on)) if on == enabled));
        replies.send(Ok(Reply::StartupConfigured(enabled))).unwrap();
        state.tick(false, false);
        assert_eq!(state.snapshot.as_ref().unwrap().autostart, Ok(enabled));
        assert_eq!(state.message, "Startup configuration updated.");
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        assert!(requests.try_recv().is_err());
        let mut refreshed = snapshot();
        refreshed.autostart = Ok(enabled);
        replies.send(Ok(Reply::Snapshot(refreshed))).unwrap();
        state.tick(false, false);
        assert_eq!(state.snapshot.as_ref().unwrap().autostart, Ok(enabled));
        assert!(!state.busy);
    }
}

#[test]
fn cache_reply_does_not_discard_a_queued_invitation() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    assert!(matches!(
        tick_cache_page(&mut state, &requests, &replies, now),
        Some(Request::Cache)
    ));
    state.dialog = Some(Dialog::Invite);
    assert!(state.try_send(Request::Invite("fixture:47070".into())));
    assert!(matches!(requests.try_recv(), Ok(Request::Invite(_))));
    replies.send(Ok(Reply::Cache(Default::default()))).unwrap();
    replies
        .send(Ok(Reply::Invite("dummy".to_string().into())))
        .unwrap();
    state.tick_at(false, false, now);
    assert_eq!(state.invite.as_str(), "dummy");
}

#[test]
fn routing_queries_are_nonblocking_and_discard_stale_repository_replies() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    let first = std::path::absolute("first-repository").unwrap();
    let second = std::path::absolute("second-repository").unwrap();
    state.select_repository(Some(first.clone()));
    assert!(state.next_wake(false, false).is_some());
    state.tick_at(false, false, now);
    assert!(matches!(requests.try_recv(), Ok(Request::RouteStatus(path)) if path == first));
    assert!(!state.busy);
    assert!(state.next_wake(false, false).is_none());
    state.select_repository(Some(second.clone()));
    replies
        .send(Ok(Reply::RoutingStatus(crabfarm::route::Status {
            registered: true,
            ..Default::default()
        })))
        .unwrap();
    state.tick_at(false, false, now);
    assert!(
        state.routing.is_none(),
        "old repository must not look covered"
    );
    assert!(matches!(requests.try_recv(), Ok(Request::RouteStatus(path)) if path == second));
    replies
        .send(Ok(Reply::RoutingStatus(Default::default())))
        .unwrap();
    state.tick_at(false, false, now);
    assert!(!state.routing.as_ref().unwrap().registered);
    state.select_repository(None);
    assert!(state.routing.is_none());
    state.tick_at(false, false, now);
    assert!(requests.try_recv().is_err());
}

#[test]
fn routing_status_failure_is_unknown_and_polling_retries_without_replacing_notices() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    let path = std::path::absolute("fixture-repository").unwrap();
    state.select_repository(Some(path.clone()));
    state.set_message("Existing notice", now);
    state.tick_at(false, false, now);
    assert!(matches!(requests.try_recv(), Ok(Request::RouteStatus(_))));
    replies.send(Err(Failure::RoutingStatus)).unwrap();
    state.tick_at(false, false, now);
    assert!(state.routing.is_none());
    assert_eq!(state.message, "Existing notice");
    state.tick_at(true, false, now + Duration::from_secs(3));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    replies.send(Ok(Reply::Snapshot(snapshot()))).unwrap();
    state.tick_at(true, false, now + Duration::from_secs(3));
    assert!(matches!(requests.try_recv(), Ok(Request::RouteStatus(selected)) if selected == path));
}

#[test]
fn routing_worker_disconnect_clears_coverage_and_stops_immediate_wakes() {
    let (mut state, requests, replies) = State::for_test();
    state.select_repository(Some(std::path::absolute("fixture-repository").unwrap()));
    let now = state.last_poll;
    state.tick_at(false, false, now);
    assert!(matches!(requests.try_recv(), Ok(Request::RouteStatus(_))));
    state.routing = Some(Default::default());
    drop(replies);
    state.tick_at(false, false, now);
    assert!(state.routing.is_none());
    assert!(!state.routing_loading());
    assert!(!state.busy && !state.enabling_routing);
    assert!(
        state.next_wake(true, false).is_some(),
        "error notice must expire"
    );
    state.tick_at(false, false, now + Duration::from_secs(15));
    assert!(state.next_wake(true, false).is_none());
}

#[test]
fn machine_test_failure_after_background_reply_clears_only_running_indicator() {
    use std::sync::mpsc;
    let (started, events) = mpsc::channel();
    let (release, waits) = mpsc::channel();
    let worker = Worker::spawn(move |request| {
        started.send(()).unwrap();
        waits.recv_timeout(Duration::from_secs(5)).unwrap();
        match request {
            Request::Snapshot => Ok(Reply::Snapshot(snapshot())),
            Request::MachineTest { .. } => anyhow::bail!("private path, environment, key or token"),
            _ => panic!("unexpected request"),
        }
    });
    let mut state = State::with_worker(worker);
    let now = state.last_poll;
    let peer = crabfarm::proto::NodeId([7; 16]);
    let previous = (crabfarm::proto::NodeId([8; 16]), true);
    state
        .machine_tests
        .insert(previous, (crabfarm::proto::MachineTestOutcome::Passed, 500));
    state.machine_checks.checked = true;
    state.machine_checks.maintenance_message = "existing checks".into();
    state.tick_at(true, false, now + Duration::from_secs(3));
    events.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(state.try_send(Request::MachineTest {
        peer,
        reverse: false
    }));
    state.testing_machine = Some((peer, false));
    release.send(()).unwrap();
    events.recv_timeout(Duration::from_secs(5)).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(4));
    assert!(
        state.busy,
        "older background reply must not complete the machine test"
    );
    assert_eq!(state.testing_machine, Some((peer, false)));
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.busy && Instant::now() < deadline {
        state.tick_at(false, false, now + Duration::from_secs(5));
        std::thread::yield_now();
    }
    assert!(!state.busy);
    assert!(
        state.testing_machine.is_none(),
        "failed test must no longer appear to run"
    );
    assert_eq!(
        state.message,
        "Could not read the machine test result. Check node status and retry."
    );
    assert!(state.snapshot.is_some());
    assert!(state.machine_tests.contains_key(&previous));
    assert!(state.machine_checks.checked);
    assert_eq!(state.machine_checks.maintenance_message, "existing checks");
}

#[test]
fn unfocused_status_poll_retains_running_job_samples() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    assert_eq!(
        state.next_wake(false, false),
        Some(now + Duration::from_secs(3))
    );
    state.tick_at(false, false, now + Duration::from_secs(3));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    let mut live = snapshot();
    live.running = true;
    live.local = Some(crabfarm::proto::Status {
        node_id: crabfarm::proto::NodeId([1; 16]),
        node_name: "fixture".into(),
        host_triple: "x86_64-pc-windows-msvc".into(),
        slots_total: 4,
        slots_busy: 2,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    });
    live.counters = vec![
        ("running_local".into(), 0),
        ("running_remote".into(), 0),
        ("running_history.count".into(), 2),
        ("running_history.0.local".into(), 0),
        ("running_history.0.remote".into(), 0),
        ("running_history.0.serving".into(), 0),
        ("running_history.1.local".into(), 3),
        ("running_history.1.remote".into(), 1),
        ("running_history.1.serving".into(), 2),
    ];
    replies.send(Ok(Reply::Snapshot(live))).unwrap();
    state.tick_at(false, false, now + Duration::from_secs(3));
    assert_eq!(
        state.job_history.bins(now + Duration::from_secs(3))[58],
        Some(crate::activity::Counts {
            local: 3,
            remote: 1,
            serving: 2,
        })
    );
    assert_eq!(
        state.next_wake(false, false),
        Some(now + Duration::from_secs(6))
    );
}
