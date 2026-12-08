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
    }
}

fn snapshot(jobs: Vec<JobActivity>) -> Snapshot {
    Snapshot {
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
fn arrivals_follow_identity_and_do_not_replay_on_refresh() {
    let now = Instant::now();
    let mut animations = Animations::default();
    let mut history = snapshot(vec![job(1, JobState::Running)]);
    animations.observe(Some(&history), now, true);
    assert!(
        !animations.is_running(),
        "initial retained history is static"
    );
    history
        .jobs
        .as_mut()
        .unwrap()
        .insert(0, job(2, JobState::Queued));
    animations.observe(Some(&history), now, true);
    assert_eq!(animations.effect(JobId([2; 16]), now).arrival, 1.);
    assert_eq!(animations.effect(JobId([1; 16]), now).arrival, 0.);
    let later = now + Duration::from_millis(200);
    animations.observe(Some(&history), later, true);
    let strength = animations.effect(JobId([2; 16]), later).arrival;
    assert!(
        strength > 0. && strength < 1.,
        "refresh must not restart an arrival"
    );
    animations.expire(now + ARRIVAL_DURATION);
    assert!(!animations.is_running());
    animations.observe(Some(&history), now + ARRIVAL_DURATION, true);
    assert!(!animations.is_running());
}

#[test]
fn success_pulses_once_even_when_it_interrupts_an_arrival() {
    let now = Instant::now();
    let mut animations = Animations::default();
    let mut history = snapshot(vec![]);
    animations.observe(Some(&history), now, true);
    history.jobs = Some(vec![job(1, JobState::Running)]);
    animations.observe(Some(&history), now, true);
    history.jobs.as_mut().unwrap()[0].state = JobState::Succeeded;
    let completed = now + Duration::from_millis(100);
    animations.observe(Some(&history), completed, true);
    assert_eq!(animations.effect(JobId([1; 16]), completed).success, 1.);
    assert!(animations.effect(JobId([1; 16]), completed).arrival > 0.);
    let later = completed + Duration::from_millis(300);
    animations.observe(Some(&history), later, true);
    assert!(animations.effect(JobId([1; 16]), later).success < 1.);
    animations.expire(completed + SUCCESS_DURATION);
    assert!(!animations.is_running());
}

#[test]
fn failures_and_background_updates_do_not_animate_and_node_changes_reset_history() {
    let now = Instant::now();
    let mut animations = Animations::default();
    let mut history = snapshot(vec![job(1, JobState::Running)]);
    animations.observe(Some(&history), now, true);
    history.jobs.as_mut().unwrap()[0].state = JobState::Failed;
    animations.observe(Some(&history), now, true);
    assert!(!animations.is_running());
    history
        .jobs
        .as_mut()
        .unwrap()
        .push(job(2, JobState::Running));
    animations.observe(Some(&history), now, false);
    history.jobs.as_mut().unwrap()[1].state = JobState::Succeeded;
    animations.observe(Some(&history), now, false);
    animations.observe(Some(&history), now, true);
    assert!(
        !animations.is_running(),
        "opening Activity must not replay background updates"
    );
    history
        .jobs
        .as_mut()
        .unwrap()
        .push(job(3, JobState::Succeeded));
    animations.observe(Some(&history), now, true);
    assert_eq!(animations.effect(JobId([3; 16]), now).success, 1.);
    history.local.as_mut().unwrap().node_id = NodeId([9; 16]);
    animations.observe(Some(&history), now, true);
    assert!(
        !animations.is_running(),
        "switching nodes must not animate retained history"
    );
    history.jobs = Some(vec![]);
    animations.observe(Some(&history), now, true);
    assert!(animations.observed.is_empty());
    assert!(!animations.is_running());
}

#[test]
fn frames_leave_selectable_metadata_intact_and_only_visible_rows_drive_frames() {
    use crate::{
        dashboard::{Block, Message},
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
    let _ = ui.update(Message::Cell(row_index, 0, text_editor::Action::SelectAll));
    ui.state
        .snapshot
        .as_mut()
        .unwrap()
        .jobs
        .as_mut()
        .unwrap()
        .insert(0, job(2, JobState::Running));
    ui.rebuild();
    assert!(ui.activity_animation_running());
    let row = ui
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
    assert_eq!(row[0].selection().as_deref(), Some("same_crate"));
    let metadata = ui.blocks.as_ptr();
    let _ = ui.update(Message::AnimationFrame(ui.animation_now + ARRIVAL_DURATION));
    assert_eq!(
        metadata,
        ui.blocks.as_ptr(),
        "animation frames must not recompose editors"
    );
    assert!(!ui.activity_animation_running());
    ui.state
        .snapshot
        .as_mut()
        .unwrap()
        .jobs
        .as_mut()
        .unwrap()
        .insert(0, job(3, JobState::Succeeded));
    ui.rebuild();
    assert!(ui.activity_animation_running());
    let _ = ui.update(Message::Input(
        crate::dashboard::Input::Search,
        zeroize::Zeroizing::new("absent".into()),
    ));
    assert!(
        !ui.activity_animation_running(),
        "filtered-out effects must not drive frames"
    );
}
