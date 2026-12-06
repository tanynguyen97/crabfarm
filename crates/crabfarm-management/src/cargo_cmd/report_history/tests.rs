use super::*;

fn save_at(home: &Path, text: &str, now: u64) -> anyhow::Result<()> {
    save_with_clock(home, text, || Ok(now))
}

fn history(home: &Path) -> VecDeque<Report> {
    serde_json::from_slice(&std::fs::read(home.join("build-reports/history.json")).unwrap())
        .unwrap()
}

#[test]
fn expired_reports_are_removed_and_fresh_reports_survive() {
    let dir = tempfile::tempdir().unwrap();
    save_at(dir.path(), "expired", 1).unwrap();
    save_at(dir.path(), "recent", RETENTION_SECS).unwrap();
    save_at(dir.path(), "new", RETENTION_SECS + 1).unwrap();
    let reports = history(dir.path());
    assert_eq!(
        reports.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
        ["recent", "new"]
    );
}

#[test]
fn count_and_escaped_byte_limits_evict_oldest_first() {
    for text in ["small".to_owned(), "\"".repeat(8_000)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("build-reports/history.json");
        let reports = (0..MAX_REPORTS)
            .map(|i| Report {
                created_unix_secs: 1,
                text: format!("{i}:{text}"),
            })
            .collect::<VecDeque<_>>();
        // Oversized input is discarded without an unbounded read.
        crate::secfile::write_private(&path, &serde_json::to_vec(&reports).unwrap()).unwrap();
        save_at(dir.path(), "latest", 2).unwrap();
        let reports = history(dir.path());
        assert!(reports.len() <= MAX_REPORTS);
        assert_eq!(reports.back().unwrap().text, "latest");
        assert!(std::fs::metadata(path).unwrap().len() <= MAX_BYTES as u64);
        if text.len() < 10 {
            assert_eq!(reports.front().unwrap().text, "1:small");
        } else {
            assert_eq!(reports.len(), 1);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let text = "\"".repeat(8_000);
    for i in 0..75 {
        save_at(dir.path(), &format!("{i}:{text}"), 1).unwrap();
    }
    let reports = history(dir.path());
    assert!(reports.len() < 75);
    assert!(reports.front().unwrap().text.starts_with("10:"));
}

#[test]
fn concurrent_writes_keep_all_reports_and_invalid_history_recovers() {
    let dir = tempfile::tempdir().unwrap();
    crate::secfile::write_private(&dir.path().join("build-reports/history.json"), b"truncated")
        .unwrap();
    std::thread::scope(|scope| {
        for i in 0..8 {
            let home = dir.path();
            scope.spawn(move || save_at(home, &i.to_string(), 1).unwrap());
        }
    });
    assert_eq!(history(dir.path()).len(), 8);
    assert!(!dir.path().join("build-reports/history.json.tmp").exists());
}
