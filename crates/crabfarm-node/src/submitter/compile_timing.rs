//! Node-lifetime compile timing grouped by an estimate of package source size.

#[cfg(test)]
mod tests;

use super::{Liveness, Node};
use std::path::Path;
use std::time::Duration;
use walkdir::WalkDir;

const MAX_ENTRIES: usize = 10_000;

pub(super) enum CompileDestination {
    Local,
    Remote,
}

impl CompileDestination {
    fn name(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

fn source_bytes(root: &Path) -> Option<u64> {
    let mut bytes = 0u64;
    for (index, entry) in WalkDir::new(root)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            entry.depth() == 0
                || (!name.starts_with('.')
                    && !(entry.depth() == 1 && name == "target" && entry.file_type().is_dir()))
        })
        .enumerate()
    {
        if index >= MAX_ENTRIES {
            return None;
        }
        let entry = entry.ok()?;
        if entry.file_type().is_file() && entry.path().extension().is_some_and(|ext| ext == "rs") {
            bytes = bytes.checked_add(entry.metadata().ok()?.len())?;
        }
    }
    (bytes > 0).then_some(bytes)
}

fn size_band(bytes: u64) -> &'static str {
    // Use the lower bound as the counter key for each new band.
    match bytes {
        b if b < 64 << 10 => "small",
        b if b < 1 << 20 => "medium",
        b if b < 16 << 20 => "1mib",
        b if b < 256 << 20 => "16mib",
        b if b < 1 << 30 => "256mib",
        b if b < 4 << 30 => "1gib",
        b if b < 16 << 30 => "4gib",
        _ => "16gib",
    }
}

impl Node {
    pub(super) async fn record_compile_timing(
        &self,
        destination: CompileDestination,
        live: &Liveness,
        elapsed: Duration,
    ) {
        let source = if let Some(root) = &live.package_root
            && let Ok(_permit) = self.prep_sem.try_acquire()
        {
            let root = root.clone();
            self.tasks
                .blocking(move || source_bytes(&root))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let destination = destination.name();
        let elapsed = elapsed.as_millis() as u64;
        let samples_key = format!("compile_{destination}_samples");
        let time_key = format!("compile_{destination}_ms");
        if let Some(bytes) = source {
            let size = size_band(bytes);
            let prefix = format!("compile_{destination}_source.{size}");
            self.count_many(&[
                (&samples_key, 1),
                (&time_key, elapsed),
                (&format!("{prefix}.samples"), 1),
                (&format!("{prefix}.ms"), elapsed),
                (&format!("{prefix}.bytes"), bytes),
            ]);
        } else {
            self.count_many(&[(&samples_key, 1), (&time_key, elapsed)]);
        }
    }
}
