use super::*;

#[test]
fn relative_start_times_are_compact_at_unit_boundaries() {
    let started = 1_800_000_000_123u64;
    for (age_seconds, expected) in [
        (0, "0s ago"),
        (30, "30s ago"),
        (59, "59s ago"),
        (60, "1m ago"),
        (83, "1m23s ago"),
        (3_599, "59m59s ago"),
        (3_600, "1h ago"),
        (4_980, "1h23m ago"),
        (86_399, "23h59m ago"),
        (86_400, "1d ago"),
        (90_000, "1d1h ago"),
        (7 * 86_400, "7d ago"),
    ] {
        assert_eq!(
            relative_start_time(started, i128::from(started) + age_seconds * 1_000),
            expected
        );
    }
    assert_eq!(
        relative_start_time(started, i128::from(started) + 999),
        "0s ago"
    );
    assert_eq!(
        relative_start_time(started, i128::from(started) - 1_000),
        "0s ago"
    );
    assert_eq!(relative_start_time(u64::MAX, 0), "0s ago");
}
