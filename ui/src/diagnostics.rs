//! Bounded per-process diagnostics. Never record input, payloads or error text.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

static LOG: OnceLock<Mutex<PathBuf>> = OnceLock::new();
const LIMIT: u64 = 256 * 1024;

pub(crate) fn init() {
    if let Ok(home) = crabfarm::config::data_dir() {
        let path = home
            .join("logs")
            .join(format!("ui-{}.log", std::process::id()));
        let _ = LOG.set(Mutex::new(path));
    }
    event("startup");
    std::panic::set_hook(Box::new(|info| {
        // Panic payloads can contain user input: location/backtrace only.
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        record(&format!(
            "panic location={location}\n{}",
            std::backtrace::Backtrace::force_capture()
        ));
    }));
}

pub(crate) fn event(event: &'static str) {
    record(event);
}

fn record(event: &str) {
    if let Some(log) = LOG.get()
        && let Ok(path) = log.try_lock()
    {
        let _ = append(&path, event);
    }
}

fn append(path: &Path, event: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let record = format!("{timestamp} pid={} {event}\n", std::process::id());
    let record = &record[..record.floor_char_boundary(16 * 1024)];
    let rotate = fs::metadata(path).is_ok_and(|m| m.len() + record.len() as u64 > LIMIT);
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(!rotate)
        .truncate(rotate)
        .open(path)?;
    file.write_all(record.as_bytes())?;
    file.flush()
}

#[cfg(test)]
mod tests;
