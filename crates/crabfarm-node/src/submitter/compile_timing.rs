//! Node-lifetime compile timing grouped by an estimate of package source size.

#[cfg(test)]
mod tests;

use super::{Liveness, Node};
use std::path::Path;
use std::time::{Duration, Instant};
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

/// A fixed set of measurements for one job, including incomplete attempts.
#[derive(Default)]
pub(super) struct RemoteTiming {
    pub(super) connect: Option<Duration>,
    pub(super) reserve: Option<Duration>,
    pub(super) upload: Option<Duration>,
    pub(super) sandbox: Option<Duration>,
    pub(super) compiler: Option<Duration>,
    pub(super) output: Option<Duration>,
}

pub(super) fn accumulate(slot: &mut Option<Duration>, elapsed: Duration) {
    *slot = Some(slot.unwrap_or_default().saturating_add(elapsed));
}

impl Node {
    pub(super) fn time_stage(&self, stage: &str, elapsed: Duration) {
        // Cap each observed stage at 24 hours. Peer durations are also limited
        // to the observed job window before they reach this counter.
        let ms = elapsed.min(Duration::from_secs(86_400)).as_millis() as u64;
        self.count_many(&[
            (&format!("timing.{stage}.samples"), 1),
            (&format!("timing.{stage}.ms"), ms),
        ]);
    }

    pub(super) fn time_remote(&self, live: &Liveness, accepted: bool) {
        let timing = std::mem::take(&mut *crate::node::lock(&live.remote_timing));
        let prefix = if accepted { "accepted" } else { "unused" };
        // Called once for each attempted remote job, after its outcome is known.
        self.count(&format!("timing.{prefix}.jobs"), 1);
        for (stage, elapsed) in [
            ("connect", timing.connect),
            ("reserve", timing.reserve),
            ("upload", timing.upload),
            ("sandbox", timing.sandbox),
            ("compiler", timing.compiler),
            ("output", timing.output),
        ] {
            if let Some(elapsed) = elapsed {
                self.time_stage(&format!("{prefix}.{stage}"), elapsed);
            }
        }
    }

    pub(super) fn time_since(&self, stage: &str, start: Instant) {
        self.time_stage(stage, start.elapsed());
    }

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
        self.record_measured_compile_timing(destination.name(), source, elapsed);
    }

    pub(crate) fn record_serving_compile_timing(
        &self,
        spec: &crate::proto::JobSpec,
        elapsed: Duration,
    ) {
        self.record_measured_compile_timing("serving", serving_source_bytes(spec), elapsed);
    }

    fn record_measured_compile_timing(
        &self,
        destination: &str,
        source: Option<u64>,
        elapsed: Duration,
    ) {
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

/// Use the already validated input manifest: a serving peer cannot walk the
/// submitter's package directory, and must not include generated/dependency inputs.
fn serving_source_bytes(spec: &crate::proto::JobSpec) -> Option<u64> {
    use crate::proto::{Arg, ClientPath, EnvValue, PathStyle};
    let manifest = spec.env.iter().find_map(|(key, value)| match value {
        EnvValue::Path(path) if key == "CARGO_MANIFEST_DIR" => Some(path.clone()),
        _ => None,
    });
    let root = manifest.or_else(|| {
        spec.args.iter().find_map(|arg| {
            let Arg::Path(path) = arg else {
                return None;
            };
            if !path.path.ends_with(".rs") {
                return None;
            }
            let separator = if path.style == PathStyle::Windows {
                '\\'
            } else {
                '/'
            };
            let (parent, _) = path.path.rsplit_once(separator)?;
            // Preserve a bare Unix/drive root.
            let parent = format!("{parent}{separator}");
            ClientPath::parse(path.style, &parent)
        })
    })?;
    let mut bytes = 0u64;
    for input in &spec.inputs {
        if !input.path.starts_with(&root) {
            continue;
        }
        let relative = input
            .path
            .path
            .get(root.path.len()..)?
            .trim_start_matches(['/', '\\']);
        let parts: Vec<_> = relative.split(['/', '\\']).collect();
        if !relative.ends_with(".rs")
            || parts.iter().any(|part| part.starts_with('.'))
            || (parts.len() > 1 && parts[0] == "target")
        {
            continue;
        }
        bytes = bytes.checked_add(input.size)?;
    }
    (bytes > 0).then_some(bytes)
}
