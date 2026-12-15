use super::*;
use crabfarm::proto::{JobActivity, JobDestination, Status};

fn job(id: u8, state: JobState) -> JobActivity {
    JobActivity {
        job_id: JobId([id; 16]),
        crate_name: "same_crate".into(),
        started_unix_ms: 0,
        elapsed_ms: 0,
        destination: Some(JobDestination::Local),
        state,
        local_reason: None,
        repo_name: Some("same_repo".into()),
    }
}

fn snapshot(jobs: Vec<JobActivity>) -> Snapshot {
    Snapshot {
        repositories: vec![],
        in_farm: true,
        can_invite: false,
        invite_addresses: vec![],
        running: true,
        autostart: Err(crate::backend::StartupUnavailable::DataHome),
        local: Some(Status {
            node_id: NodeId([1; 16]),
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
        jobs: Some(jobs),
    }
}

#[test]
fn arrival_highlight_stays_constant_until_a_normal_refresh_expires_it() {
    let now = Instant::now();
    let mut highlights = Highlights::default();
    let mut history = snapshot(vec![job(1, JobState::Running)]);
    highlights.observe(Some(&history), now, true);
    assert!(
        highlights.recent.is_empty(),
        "initial retained history is static"
    );
    history
        .jobs
        .as_mut()
        .unwrap()
        .insert(0, job(2, JobState::Queued));
    highlights.observe(Some(&history), now, true);
    assert_eq!(highlights.highlight(JobId([2; 16])), Highlight::Arrival);
    assert_eq!(highlights.highlight(JobId([1; 16])), Highlight::None);
    for elapsed in [200, 1_999] {
        highlights.observe(Some(&history), now + Duration::from_millis(elapsed), true);
        assert_eq!(highlights.highlight(JobId([2; 16])), Highlight::Arrival);
    }
    // Merely drawing/querying a highlight never advances it or needs a frame clock.
    assert_eq!(highlights.highlight(JobId([2; 16])), Highlight::Arrival);
    highlights.observe(Some(&history), now + HIGHLIGHT_DURATION, true);
    assert!(highlights.recent.is_empty());
    highlights.observe(Some(&history), now + HIGHLIGHT_DURATION * 2, true);
    assert!(
        highlights.recent.is_empty(),
        "unchanged snapshots must not replay highlights"
    );
}

#[test]
fn success_replaces_arrival_for_a_full_static_period_without_replaying() {
    let now = Instant::now();
    let mut highlights = Highlights::default();
    let mut history = snapshot(vec![]);
    highlights.observe(Some(&history), now, true);
    history.jobs = Some(vec![job(1, JobState::Running)]);
    highlights.observe(Some(&history), now, true);
    let completed = now + Duration::from_millis(1_500);
    history.jobs.as_mut().unwrap()[0].state = JobState::Succeeded;
    highlights.observe(Some(&history), completed, true);
    assert_eq!(highlights.highlight(JobId([1; 16])), Highlight::Success);
    highlights.observe(
        Some(&history),
        completed + Duration::from_millis(1_999),
        true,
    );
    assert_eq!(highlights.highlight(JobId([1; 16])), Highlight::Success);
    highlights.observe(Some(&history), completed + HIGHLIGHT_DURATION, true);
    assert!(highlights.recent.is_empty());
    highlights.observe(Some(&history), completed + HIGHLIGHT_DURATION * 2, true);
    assert!(highlights.recent.is_empty());
}

#[test]
fn failures_and_background_updates_do_not_highlight_and_node_changes_reset_history() {
    let now = Instant::now();
    let mut highlights = Highlights::default();
    let mut history = snapshot(vec![job(1, JobState::Running)]);
    highlights.observe(Some(&history), now, true);
    history.jobs.as_mut().unwrap()[0].state = JobState::Failed;
    highlights.observe(Some(&history), now, true);
    assert!(highlights.recent.is_empty());
    history
        .jobs
        .as_mut()
        .unwrap()
        .push(job(2, JobState::Running));
    highlights.observe(Some(&history), now, false);
    history.jobs.as_mut().unwrap()[1].state = JobState::Succeeded;
    highlights.observe(Some(&history), now, false);
    highlights.observe(Some(&history), now, true);
    assert!(
        highlights.recent.is_empty(),
        "opening Activity must not replay background updates"
    );
    history
        .jobs
        .as_mut()
        .unwrap()
        .push(job(3, JobState::Succeeded));
    highlights.observe(Some(&history), now, true);
    assert_eq!(highlights.highlight(JobId([3; 16])), Highlight::Success);
    history.local.as_mut().unwrap().node_id = NodeId([9; 16]);
    highlights.observe(Some(&history), now, true);
    assert!(
        highlights.recent.is_empty(),
        "switching nodes must not highlight retained history"
    );
    history.jobs = Some(vec![]);
    highlights.observe(Some(&history), now, true);
    assert!(highlights.observed.is_empty());
    assert!(highlights.recent.is_empty());
}

#[test]
fn hidden_pages_and_missing_snapshots_clear_highlights() {
    let now = Instant::now();
    let mut highlights = Highlights::default();
    let mut history = snapshot(vec![]);
    highlights.observe(Some(&history), now, true);
    history.jobs = Some(vec![job(1, JobState::Succeeded)]);
    highlights.observe(Some(&history), now, true);
    assert_eq!(highlights.highlight(JobId([1; 16])), Highlight::Success);
    highlights.observe(Some(&history), now, false);
    highlights.observe(Some(&history), now, true);
    assert!(highlights.recent.is_empty());
    highlights.observe(None, now, true);
    assert!(highlights.observed.is_empty());
    assert_eq!(highlights.node, None);
    highlights.observe(Some(&history), now, true);
    assert!(
        highlights.recent.is_empty(),
        "reconnected history is static"
    );
}

#[test]
fn highlight_expiry_and_filtering_preserve_selectable_metadata_without_replaying() {
    use crate::{
        dashboard::{Action, Block, Dashboard, Input, Message},
        model::Tab,
        state::State,
    };
    use iced::{widget::text_editor, window};
    let (mut state, _, _) = State::for_test();
    state.tab = Tab::Activity;
    state.snapshot = Some(Box::new(snapshot(vec![job(1, JobState::Running)])));
    let mut ui = Dashboard::with_state(state, window::Id::unique());
    let row_index = ui
        .blocks
        .iter()
        .position(|block| {
            matches!(
                block,
                Block::JobRow {
                    id: Some(JobId([1, ..])),
                    ..
                }
            )
        })
        .unwrap();
    let _ = ui.update(Message::Cell(row_index, 1, text_editor::Action::SelectAll));
    ui.state
        .snapshot
        .as_mut()
        .unwrap()
        .jobs
        .as_mut()
        .unwrap()
        .insert(0, job(2, JobState::Running));
    ui.rebuild();
    assert_eq!(
        ui.activity_highlights.highlight(JobId([2; 16])),
        Highlight::Arrival
    );
    for (_, at) in ui.activity_highlights.recent.values_mut() {
        *at -= HIGHLIGHT_DURATION;
    }
    ui.rebuild();
    assert!(ui.activity_highlights.recent.is_empty());
    let cells = ui
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::JobRow {
                id: Some(JobId([1, ..])),
                cells,
                ..
            } => Some(cells),
            _ => None,
        })
        .unwrap();
    assert_eq!(cells[0].text(), "same_repo");
    assert_eq!(cells[1].selection().as_deref(), Some("same_crate"));
    let _ = ui.update(Message::Input(
        Input::Search,
        zeroize::Zeroizing::new("absent".into()),
    ));
    let _ = ui.update(Message::Act(Action::ClearFilters));
    let _ = ui.update(Message::Act(Action::ActivityPage(0)));
    assert!(
        ui.activity_highlights.recent.is_empty(),
        "filter/page changes must not replay highlights"
    );
}

#[test]
fn activity_highlights_do_not_add_a_frame_subscription() {
    use crate::{dashboard::Dashboard, model::Tab, state::State};
    let (mut state, _, _) = State::for_test();
    state.tab = Tab::Activity;
    state.snapshot = Some(Box::new(snapshot(vec![])));
    let mut ui = Dashboard::with_state(state, iced::window::Id::unique());
    let subscriptions = ui.subscription().units();
    ui.state.snapshot.as_mut().unwrap().jobs = Some(vec![job(1, JobState::Running)]);
    ui.rebuild();
    assert_eq!(
        ui.subscription().units(),
        subscriptions,
        "an arrival must not start a frame timer"
    );
    ui.state.snapshot.as_mut().unwrap().jobs.as_mut().unwrap()[0].state = JobState::Succeeded;
    ui.rebuild();
    assert_eq!(
        ui.subscription().units(),
        subscriptions,
        "success must not start a frame timer"
    );
}
