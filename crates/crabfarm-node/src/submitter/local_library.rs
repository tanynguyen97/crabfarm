//! Local-only wrapper admission and dependency recording.

use super::{Liveness, SubmissionGuard, SubmitInfo};
use crate::link::Link;
use crate::node::{Node, lock};
use crate::proto::{
    ClientPath, JobActivity, JobId, JobState, LocalReason, MAX_TRACKED_LOCAL_EXTERNS,
    MAX_TRACKED_LOCAL_OUTPUTS, MAX_TRACKED_LOCAL_PATH, PathStyle, log_safe,
};
use std::sync::Arc;

pub(super) fn valid_plan(produces: &[ClientPath], externs: &[ClientPath]) -> bool {
    let style = crate::paths::host_style();
    let valid_path = |path: &ClientPath| {
        path.style == style
            && path.path.len() <= MAX_TRACKED_LOCAL_PATH
            && ClientPath::parse(style, &path.path).as_ref() == Some(path)
    };
    !produces.is_empty()
        && produces.len() <= MAX_TRACKED_LOCAL_OUTPUTS
        && externs.len() <= MAX_TRACKED_LOCAL_EXTERNS
        && produces.iter().all(|path| {
            valid_path(path)
                && (path.path.ends_with(".rmeta")
                    || path.path.ends_with(".rlib")
                    || crate::depgraph::is_proc_macro_lib(path))
                && !externs.contains(path)
        })
        && externs.iter().all(valid_path)
}

impl Node {
    pub(super) fn note_local_tracking_disconnect(&self, live: &Liveness) {
        self.count("local_library.tracking_disconnected", 1);
        tracing::debug!(job_id = ?*lock(&live.job), "local library tracking ended before compiler status");
    }

    pub(super) async fn handle_local_compiler(
        self: &Arc<Self>,
        link: &mut Link,
        job_id: JobId,
        crate_name: String,
        reason: LocalReason,
        plan: Option<(Vec<ClientPath>, Vec<ClientPath>)>,
        repo_name: Option<String>,
    ) {
        // Neither form collects inputs, contacts peers or enters result caching.
        let live = Liveness::for_compiler(None, plan.is_some());
        *lock(&live.job) = Some(job_id);
        lock(&self.activity).push(JobActivity {
            job_id,
            crate_name: log_safe(&crate_name),
            repo_name: crate::proto::sanitize_repo_name(repo_name),
            started_unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            elapsed_ms: 0,
            destination: None,
            state: JobState::Queued,
            local_reason: Some(reason),
        });
        let gate = live.clone();
        let _ticker =
            link.keepalive_ticker(crate::ipc::KEEPALIVE_INTERVAL, move || gate.keepalive_due());
        let (produces, externs) = plan.unwrap_or_default();
        let info = SubmitInfo {
            repo_name: None,
            produces,
            outputs: Vec::new(),
            externs,
            input: ClientPath::parse(PathStyle::Posix, "/").expect("valid root"),
            search_dirs: Vec::new(),
            link_libs: Vec::new(),
        };
        let _submission = if live.track_local_artifacts {
            let generation = lock(&self.depgraph).begin_announced(&info.produces, &info.externs);
            let _ = live.generation.set(generation);
            Some(SubmissionGuard {
                node: self,
                live: &live,
                produces: &info.produces,
                generation,
            })
        } else {
            None
        };
        self.local_phase(link, reason, &info, &live, None).await;
        self.note_disconnected(&live);
    }
}
