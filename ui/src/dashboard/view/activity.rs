//! Filtered, pageable activity metadata composition.

use super::super::dialogs::{heading, note};
use super::super::{Action, Block, Dashboard, Input};
use super::pages::{buttons, utc};
use crate::activity::{DestinationFilter, StatusFilter};
use iced::widget::text_editor;

// Bound layout/event work for selectable cells; all retained jobs remain pageable.
pub(super) const ACTIVITY_PAGE_SIZE: usize = 25;

impl Dashboard {
    pub(super) fn compose_activity(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        if let Some(jobs) = s
            .snapshot
            .as_ref()
            .filter(|s| s.local.is_some())
            .and_then(|s| s.jobs.as_ref())
        {
            b.push(Block::Input(Input::Search, "Search crate name"));
            buttons(
                b,
                DestinationFilter::ALL
                    .into_iter()
                    .map(|f| (f.label(), Action::Destination(f), true))
                    .collect(),
            );
            buttons(
                b,
                StatusFilter::ALL
                    .into_iter()
                    .map(|f| (f.label(), Action::Status(f), true))
                    .collect(),
            );
            buttons(b, vec![("Clear filters", Action::ClearFilters, true)]);
            let filtered = self.filters.apply(jobs, &self.search);
            let pages = filtered.len().div_ceil(ACTIVITY_PAGE_SIZE).max(1);
            let index = self.activity_page.min(pages - 1);
            note(
                b,
                format!(
                    "Page {} of {pages} · {} of {} jobs · last 7 days · newest first",
                    index + 1,
                    filtered.len(),
                    jobs.len()
                ),
            );
            buttons(
                b,
                vec![
                    (
                        "Previous page",
                        Action::ActivityPage(index.saturating_sub(1)),
                        index > 0,
                    ),
                    (
                        "Next page",
                        Action::ActivityPage(index + 1),
                        index + 1 < pages,
                    ),
                ],
            );
            b.push(Block::JobRow(
                [
                    "Crate",
                    "Destination",
                    "Status",
                    "Started (UTC)",
                    "Elapsed",
                    "Local reason",
                ]
                .map(text_editor::Content::with_text),
            ));
            if filtered.is_empty() && !jobs.is_empty() {
                note(
                    b,
                    "No jobs match these filters. Clear filters to show all retained jobs.",
                );
            }
            for job in filtered
                .into_iter()
                .skip(index * ACTIVITY_PAGE_SIZE)
                .take(ACTIVITY_PAGE_SIZE)
            {
                let destination = match job.destination {
                    Some(
                        destination @ (crabfarm::proto::JobDestination::Remote(id)
                        | crabfarm::proto::JobDestination::Serving(id)),
                    ) => format!(
                        "{} · {}",
                        if matches!(destination, crabfarm::proto::JobDestination::Serving(_)) {
                            "Serving"
                        } else {
                            "Remote"
                        },
                        s.snapshot
                            .as_ref()
                            .and_then(|s| s.peers.iter().find(|(p, _)| p.node_id == id))
                            .map(|(p, _)| p.node_name.clone())
                            .unwrap_or_else(|| id.to_hex()[..8].to_string())
                    ),
                    Some(crabfarm::proto::JobDestination::Local) => "Local".into(),
                    Some(crabfarm::proto::JobDestination::Cache) => "Cache".into(),
                    None => "Pending".into(),
                };
                b.push(Block::JobRow(
                    [
                        job.crate_name.clone(),
                        destination,
                        format!("{:?}", job.state),
                        utc(job.started_unix_ms / 1000),
                        format!("{:.2}s", job.elapsed_ms as f64 / 1000.),
                        job.local_reason
                            .map_or_else(|| "—".into(), |r| format!("{r:?}")),
                    ]
                    .map(|s| text_editor::Content::with_text(&s)),
                ));
            }
            if jobs.is_empty() {
                note(b, "No jobs retained from the last seven days.");
            }
        } else {
            note(
                b,
                "No live job history available. A node update/restart may be required.",
            );
        }
        heading(b, "Summary since node restart");
        if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
            note(
                b,
                format!(
                    "{} remote jobs completed · {} failures/retries · {} jobs served for peers",
                    s.counter("remote_ok"),
                    s.counter("remote_failed") + s.counter("remote_exit_nonzero"),
                    s.counter("served")
                ),
            );
            if let Some(snapshot) = &s.snapshot {
                for (key, count) in &snapshot.counters {
                    if let Some(reason) = key.strip_prefix("local.") {
                        note(b, format!("{reason}: {count}"));
                    }
                }
            }
            note(
                b,
                "Linking, build scripts and incremental compilation normally stay local. Jobs bypassing this node are not recorded.",
            );
        } else {
            note(b, "No live counters available.");
        }
    }
}
