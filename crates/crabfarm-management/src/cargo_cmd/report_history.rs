//! Private aggregate reports, bounded on each write; no project or job data.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::Read as _;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_BYTES: usize = 1 << 20;
const MAX_REPORTS: usize = 1_000;
const MAX_REPORT_BYTES: usize = 16 << 10;
const RETENTION_SECS: u64 = 7 * 24 * 60 * 60;

#[derive(Serialize, Deserialize)]
struct Report {
    created_unix_secs: u64,
    text: String,
}

pub(super) fn save(home: &Path, text: &str) -> anyhow::Result<()> {
    save_with_clock(home, text, || {
        Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
    })
}

fn save_with_clock(
    home: &Path,
    text: &str,
    now: impl FnOnce() -> anyhow::Result<u64>,
) -> anyhow::Result<()> {
    anyhow::ensure!(text.len() <= MAX_REPORT_BYTES, "report exceeds size limit");
    let dir = home.join("build-reports");
    std::fs::create_dir_all(&dir)?;
    // A separate stable inode serializes atomic replacements, including across
    // CLI processes. The OS releases ownership after an exit or crash.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("history.lock"))?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(1) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    }
    // Timestamp after acquiring the lock so a writer that started earlier
    // cannot discard a later writer's already saved report as future-dated.
    let now = now()?;
    let path = dir.join("history.json");
    let mut bytes = Vec::new();
    match std::fs::File::open(&path) {
        Ok(file) => {
            file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut reports: VecDeque<Report> = if bytes.len() <= MAX_BYTES {
        serde_json::from_slice(&bytes).unwrap_or_default()
    } else {
        VecDeque::new()
    };
    reports.retain(|report| {
        report.created_unix_secs <= now
            && now - report.created_unix_secs < RETENTION_SECS
            && report.text.len() <= MAX_REPORT_BYTES
    });
    reports.push_back(Report {
        created_unix_secs: now,
        text: text.into(),
    });
    // Account for JSON escaping and punctuation, not only unescaped text.
    let mut sizes = reports
        .iter()
        .map(|report| serde_json::to_vec(report).map(|bytes| bytes.len() + 1))
        .collect::<Result<VecDeque<_>, _>>()?;
    let mut size = 1 + sizes.iter().sum::<usize>();
    while reports.len() > MAX_REPORTS || size > MAX_BYTES {
        reports.pop_front();
        size -= sizes.pop_front().unwrap();
    }
    crate::secfile::write_private(&path, &serde_json::to_vec(&reports)?)
}

#[cfg(test)]
mod tests;
