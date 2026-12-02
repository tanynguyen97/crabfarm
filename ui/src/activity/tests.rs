use super::*;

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
