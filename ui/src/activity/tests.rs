use super::*;

#[test]
fn job_filters_combine_search_destination_and_status_before_paging() {
    use crabfarm::proto::{JobId, NodeId};
    let jobs: Vec<_> = (0..105)
        .map(|i| JobActivity {
            job_id: JobId([0; 16]),
            crate_name: if i == 104 { "Serde_Core" } else { "other" }.into(),
            started_unix_ms: i,
            elapsed_ms: 0,
            destination: Some(JobDestination::Remote(NodeId([1; 16]))),
            state: JobState::Succeeded,
            local_reason: None,
            repo_name: (i == 103).then(|| "needle-repo".into()),
        })
        .collect();
    let mut filters = JobFilters::default();
    assert_eq!(filters.apply(&jobs, "").len(), 105);
    filters.destination = DestinationFilter::Remote;
    filters.status = StatusFilter::Succeeded;
    let result = filters.apply(&jobs, "  SERDE  ");
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].started_unix_ms, 104);
    filters.destination = DestinationFilter::Local;
    assert!(filters.apply(&jobs, "serde").is_empty());
    // Search also matches the repository name, case-insensitively.
    filters.destination = DestinationFilter::All;
    filters.status = StatusFilter::All;
    let by_repo = filters.apply(&jobs, "  NEEDLE-Repo ");
    assert_eq!(by_repo.len(), 1);
    assert_eq!(by_repo[0].started_unix_ms, 103);
    assert_eq!(filters.apply(&jobs, "serde").len(), 1);
    assert!(DestinationFilter::Pending.matches(None));
    assert!(!DestinationFilter::Local.matches(None));
    assert!(DestinationFilter::Cache.matches(Some(JobDestination::Cache)));
    assert!(!DestinationFilter::Remote.matches(Some(JobDestination::Cache)));
    assert!(StatusFilter::Active.matches(JobState::Queued));
    assert!(StatusFilter::Active.matches(JobState::Running));
    assert!(!StatusFilter::Active.matches(JobState::Succeeded));
    assert!(StatusFilter::Disconnected.matches(JobState::Disconnected));
    assert!(StatusFilter::Failed.matches(JobState::Failed));
    assert!(!StatusFilter::Failed.matches(JobState::Disconnected));
}

#[test]
fn history_preserves_counts_and_gaps_without_fabricating_idle_jobs() {
    let now = Instant::now();
    let counts = Counts {
        local: 2,
        remote: 3,
        serving: 4,
    };
    let mut history = History::default();
    history.record(now, counts);
    history.record(now + INTERVAL * 2, Counts::default());
    let bins = history.bins(now + INTERVAL * 2);
    assert_eq!(bins[57], Some(counts));
    assert_eq!(bins[58], None);
    assert_eq!(bins[59], Some(Counts::default()));
    assert_eq!(counts.total(), 9);
    assert!(
        history
            .bins(now + INTERVAL * 62)
            .iter()
            .all(Option::is_none)
    );
    history.clear();
    assert!(history.bins(now).iter().all(Option::is_none));
}

#[test]
fn history_coalesces_rapid_refreshes_and_stays_bounded() {
    let now = Instant::now();
    let mut history = History::default();
    for i in 0..1000 {
        history.record(
            now + Duration::from_secs(i),
            Counts {
                local: i,
                ..Counts::default()
            },
        );
    }
    assert!(history.0.len() <= SAMPLES);
    assert_eq!(
        history.bins(now + Duration::from_secs(999))[59]
            .unwrap()
            .local,
        999
    );
}

#[test]
fn serving_filter_excludes_outgoing_remote_jobs() {
    use crabfarm::proto::{JobId, NodeId};
    let mut jobs = vec![JobActivity {
        job_id: JobId([1; 16]),
        crate_name: "serde".into(),
        started_unix_ms: 1,
        elapsed_ms: 0,
        destination: Some(JobDestination::Serving(NodeId([2; 16]))),
        state: JobState::Running,
        local_reason: None,
        repo_name: None,
    }];
    let mut outgoing = jobs[0].clone();
    outgoing.destination = Some(JobDestination::Remote(NodeId([2; 16])));
    jobs.push(outgoing);
    let filters = JobFilters {
        destination: DestinationFilter::Serving,
        status: StatusFilter::Active,
    };
    assert_eq!(filters.apply(&jobs, "SERDE"), vec![&jobs[0]]);
    assert!(!DestinationFilter::Remote.matches(jobs[0].destination));
    assert_eq!(JobFilters::default().apply(&jobs, "").len(), 2);
}
