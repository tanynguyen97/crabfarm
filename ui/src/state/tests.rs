use super::*;

#[test]
fn failed_join_refreshes_membership_without_exposing_backend_errors() {
    let (mut state, requests, replies) = State::for_test();
    state.send(Request::JoinFarm {
        name: "fixture".into(),
        code: "secret".to_string().into(),
    });
    assert!(matches!(requests.try_recv(), Ok(Request::JoinFarm { .. })));
    replies.send(Err(Failure::JoinFarm)).unwrap();
    state.tick(false);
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
    state.tick_at(true, now + Duration::from_secs(3));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(!state.busy, "automatic refresh must not disable controls");
    assert_eq!(state.message, "Ready");
    assert!(state.try_send(Request::Snapshot));
    assert!(requests.try_recv().is_err(), "refresh should coalesce");
    assert!(state.try_send(Request::Stop));
    assert!(matches!(requests.try_recv(), Ok(Request::Stop)));
    replies.send(Err(Failure::Snapshot)).unwrap();
    state.tick_at(false, now + Duration::from_secs(4));
    assert!(state.busy, "poll reply must not complete the queued action");
    replies.send(Err(Failure::Operation)).unwrap();
    state.tick_at(false, now + Duration::from_secs(5));
    assert!(!state.busy);
}

#[test]
fn polling_is_focus_gated_rate_limited_and_serialized() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    assert!(!state.tick_at(true, now + Duration::from_secs(2)));
    assert!(!state.tick_at(false, now + Duration::from_secs(3)));
    assert!(requests.try_recv().is_err());
    assert!(!state.tick_at(true, now + Duration::from_secs(3)));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(!state.busy);
    assert!(!state.tick_at(true, now + Duration::from_secs(4)));
    assert!(requests.try_recv().is_err());
    replies.send(Err(Failure::Snapshot)).unwrap();
    assert!(state.tick_at(true, now + Duration::from_secs(5)));
    assert!(!state.busy);
    assert!(requests.try_recv().is_err());
    assert!(!state.tick_at(true, now + Duration::from_secs(8)));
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
    assert!(state.tick_at(false, now));
    state.reveal = true;
    assert!(!state.tick_at(false, now + Duration::from_secs(599)));
    assert!(!state.invite.is_empty());
    assert!(state.tick_at(false, now + Duration::from_secs(600)));
    assert!(state.invite.is_empty());
    assert!(!state.reveal);
    assert!(state.invite_expires.is_none());
    assert!(requests.try_recv().is_err());
}

#[test]
fn completed_mutation_refreshes_snapshot_once() {
    let (mut state, requests, replies) = State::for_test();
    assert!(state.try_send(Request::ClearCache));
    assert!(matches!(requests.try_recv(), Ok(Request::ClearCache)));
    replies.send(Ok(Reply::Done("Fixture complete."))).unwrap();
    assert!(state.tick(false));
    assert_eq!(state.message, "Fixture complete.");
    assert!(state.busy);
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn worker_exit_releases_busy_state_and_stops_polling() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    state.send(Request::Diagnostics);
    assert!(matches!(requests.try_recv(), Ok(Request::Diagnostics)));
    drop(replies);
    assert!(state.tick_at(true, now));
    assert!(!state.busy);
    assert!(!state.message.is_empty());
    assert!(!state.tick_at(true, now + Duration::from_secs(10)));
    assert!(requests.try_recv().is_err());
}

#[test]
fn worker_exit_during_silent_poll_clears_readiness_and_stops_polling() {
    let (mut state, requests, replies) = State::for_test();
    let now = state.last_poll;
    assert!(!state.tick_at(true, now + Duration::from_secs(3)));
    assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
    assert!(!state.busy);
    drop(replies);
    assert!(state.tick_at(true, now + Duration::from_secs(4)));
    assert!(!state.background_poll);
    assert!(!state.worker_available);
    assert!(!state.message.is_empty());
    assert!(!state.tick_at(true, now + Duration::from_secs(10)));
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
