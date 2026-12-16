use super::*;
use crate::proto::JobState;

#[test]
fn history_survives_restart_and_marks_unfinished_jobs_disconnected() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut history = History::open(dir.path()).unwrap();
        history.push(JobActivity {
            job_id: JobId([9; 16]),
            crate_name: "persisted".into(),
            started_unix_ms: now_ms(),
            elapsed_ms: 12,
            destination: Some(crate::proto::JobDestination::Serving(crate::proto::NodeId(
                [3; 16],
            ))),
            state: JobState::Running,
            local_reason: None,
            repo_name: Some("repo".into()),
        });
    }
    let history = History::open(dir.path()).unwrap();
    let jobs = history.snapshot();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].crate_name, "persisted");
    assert_eq!(jobs[0].repo_name.as_deref(), Some("repo"));
    assert_eq!(
        jobs[0].destination,
        Some(crate::proto::JobDestination::Serving(crate::proto::NodeId(
            [3; 16]
        )))
    );
    assert_eq!(jobs[0].state, JobState::Disconnected);
}

#[test]
fn history_expires_jobs_after_seven_days() {
    let mut history = History::default();
    history.push(JobActivity {
        job_id: JobId([1; 16]),
        crate_name: "expired".into(),
        started_unix_ms: now_ms() - 7 * 24 * 60 * 60 * 1000 - 1,
        elapsed_ms: 1,
        destination: None,
        state: JobState::Succeeded,
        local_reason: None,
        repo_name: None,
    });
    assert!(history.snapshot().is_empty());
}

#[test]
fn revision_tracks_mutation_and_expiry_but_not_reads() {
    let mut history = History::default();
    let id = JobId([4; 16]);
    let empty = history.revision();
    history.push(JobActivity {
        job_id: id,
        crate_name: "fixture".into(),
        started_unix_ms: now_ms(),
        elapsed_ms: 0,
        destination: None,
        state: JobState::Running,
        local_reason: None,
        repo_name: None,
    });
    let running = history.revision();
    assert_ne!(running, empty);
    assert_eq!(history.snapshot().len(), 1);
    history.update(JobId([5; 16]), |_| panic!("missing record"));
    assert_eq!(history.revision(), running);
    history.update(id, |job| job.state = JobState::Succeeded);
    let completed = history.revision();
    assert_ne!(completed, running);

    // Simulate aging without sleeping or changing the system clock.
    crate::node::lock(&history.data).jobs[0].started_unix_ms = now_ms() - RETENTION_MS - 1;
    assert!(history.snapshot().is_empty());
    assert_ne!(history.revision(), completed);
}

#[test]
fn corrupt_history_is_reported_without_overwriting_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("activity.json");
    std::fs::write(&path, b"not json").unwrap();
    assert!(History::open(dir.path()).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"not json");
}

#[test]
fn successful_job_and_updated_result_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut history = History::open(dir.path()).unwrap();
        history.push(JobActivity {
            job_id: JobId([2; 16]),
            crate_name: "completed".into(),
            started_unix_ms: now_ms(),
            elapsed_ms: 0,
            destination: None,
            state: JobState::Queued,
            local_reason: None,
            repo_name: Some("repo".into()),
        });
        history.update(JobId([2; 16]), |job| {
            job.state = JobState::Succeeded;
            job.elapsed_ms = 125;
        });
    }
    let history = History::open(dir.path()).unwrap();
    let jobs = history.snapshot();
    assert_eq!(jobs[0].state, JobState::Succeeded);
    assert_eq!(jobs[0].elapsed_ms, 125);
}

#[test]
fn recent_jobs_are_bounded_newest_first_and_updated_in_place() {
    let mut history = History::default();
    for n in 0..=HISTORY_LIMIT {
        history.push(JobActivity {
            job_id: JobId((n as u128).to_le_bytes()),
            crate_name: format!("crate_{n}"),
            started_unix_ms: now_ms() + n as u64,
            elapsed_ms: 0,
            destination: None,
            state: JobState::Queued,
            local_reason: None,
            repo_name: Some("repo".into()),
        });
    }
    let id = JobId((HISTORY_LIMIT as u128).to_le_bytes());
    history.update(id, |job| {
        job.state = JobState::Succeeded;
        job.elapsed_ms = 42;
    });
    let jobs = history.snapshot();
    assert_eq!(jobs.len(), HISTORY_LIMIT);
    assert_eq!(jobs[0].job_id, id);
    assert_eq!(jobs[0].state, JobState::Succeeded);
    assert_eq!(jobs[0].elapsed_ms, 42);
    assert_eq!(jobs.last().unwrap().crate_name, "crate_1");
}

#[test]
fn legacy_successful_cache_jobs_get_a_destination_on_restart() {
    use crate::proto::JobDestination;
    let dir = tempfile::tempdir().unwrap();
    let jobs: Vec<_> = [
        (None, JobState::Succeeded, None),
        (None, JobState::Queued, None),
        (None, JobState::Disconnected, None),
        (None, JobState::Failed, None),
        (Some(JobDestination::Local), JobState::Succeeded, None),
        (
            None,
            JobState::Succeeded,
            Some(crate::proto::LocalReason::NoPeer),
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (destination, state, local_reason))| JobActivity {
        job_id: JobId([i as u8; 16]),
        crate_name: "legacy".into(),
        started_unix_ms: now_ms(),
        elapsed_ms: 125,
        destination,
        state,
        local_reason,
        repo_name: None,
    })
    .collect();
    std::fs::write(
        dir.path().join("activity.json"),
        serde_json::to_vec(&jobs).unwrap(),
    )
    .unwrap();
    {
        let history = History::open(dir.path()).unwrap();
        let restored = history.snapshot();
        assert_eq!(restored[0].destination, Some(JobDestination::Cache));
        assert_eq!(restored[0].state, JobState::Succeeded);
        assert_eq!(restored[0].elapsed_ms, 125);
        for i in 1..jobs.len() {
            assert_eq!(restored[i].destination, jobs[i].destination);
        }
        assert_eq!(restored[1].state, JobState::Disconnected);
    }
    let history = History::open(dir.path()).unwrap();
    assert_eq!(
        history.snapshot()[0].destination,
        Some(JobDestination::Cache)
    );
}

#[test]
fn pre_repo_history_records_load_with_no_repo_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("activity.json"),
        br#"[{"job_id":[9,9,9,9,9,9,9,9,9,9,9,9,9,9,9,9],"crate_name":"old","started_unix_ms":9999999999999,"elapsed_ms":1,"destination":"Local","state":"Succeeded","local_reason":null}]"#,
    )
    .unwrap();
    let history = History::open(dir.path()).unwrap();
    let jobs = history.snapshot();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].crate_name, "old");
    assert_eq!(jobs[0].repo_name, None);
}
