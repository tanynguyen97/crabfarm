//! Filtered, pageable activity metadata composition.

use super::super::dialogs::{heading, note};
use super::super::{Action, Block, Dashboard, Input, Message, style};
use super::pages::{buttons, local_time};
use crate::activity::{DestinationFilter, StatusFilter};
use iced::{
    Element, Length,
    widget::{button, pick_list, row, scrollable, text, text_editor, text_input},
};
use zeroize::Zeroizing;

// Bound layout/event work for selectable cells; all retained jobs remain pageable.
pub(super) const ACTIVITY_PAGE_SIZE: usize = 25;

impl Dashboard {
    pub(super) fn activity_filters(&self, interactive: bool) -> Element<'_, Message> {
        let mut search = text_input("Search crate name", &self.search)
            .id("search")
            .size(style::BODY_SIZE)
            .padding([10, 12])
            .style(style::input)
            .width(190);
        if interactive {
            search = search.on_input(|value| Message::Input(Input::Search, Zeroizing::new(value)));
        }
        let destinations = if interactive {
            &DestinationFilter::ALL[..]
        } else {
            &[]
        };
        let statuses = if interactive {
            &StatusFilter::ALL[..]
        } else {
            &[]
        };
        let destination = pick_list(destinations, Some(self.filters.destination), |filter| {
            Message::Act(Action::Destination(filter))
        })
        .text_size(style::BODY_SIZE)
        .font(style::BODY)
        .padding([10, 12])
        .width(166)
        .style(style::dropdown)
        .menu_style(style::dropdown_menu);
        let status = pick_list(statuses, Some(self.filters.status), |filter| {
            Message::Act(Action::Status(filter))
        })
        .text_size(style::BODY_SIZE)
        .font(style::BODY)
        .padding([10, 12])
        .width(150)
        .style(style::dropdown)
        .menu_style(style::dropdown_menu);
        let message = interactive.then_some(Message::Act(Action::ClearFilters));
        let clear = button(
            text("Clear filters")
                .size(style::LABEL_SIZE)
                .font(style::LABEL),
        )
        .padding([10, 12])
        .style(|theme, status| style::control(theme, status, style::Role::Secondary))
        .on_press_maybe(message.clone());
        scrollable(
            row![
                search,
                destination,
                status,
                super::super::keyboard_button::wrap(
                    clear,
                    "clear-activity-filters".into(),
                    message
                )
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
        )
        .width(Length::Fill)
        .style(style::scroll)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(6).scroller_width(6),
        ))
        .into()
    }

    pub(super) fn compose_activity(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        if let Some(jobs) = s
            .snapshot
            .as_ref()
            .filter(|s| s.local.is_some())
            .and_then(|s| s.jobs.as_ref())
        {
            b.push(Block::ActivityFilters);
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
            b.push(Block::JobRow {
                id: None,
                started_at: None,
                cells: [
                    "Crate",
                    "Destination",
                    "Status",
                    "Start time",
                    "Elapsed",
                    "Local reason",
                ]
                .map(text_editor::Content::with_text),
            });
            if filtered.is_empty() && !jobs.is_empty() {
                note(
                    b,
                    "No jobs match these filters. Clear filters to show all retained jobs.",
                );
            }
            let now_unix_ms = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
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
                b.push(Block::JobRow {
                    id: Some(job.job_id),
                    started_at: Some(local_time(job.started_unix_ms / 1000)),
                    cells: [
                        job.crate_name.clone(),
                        destination,
                        format!("{:?}", job.state),
                        relative_start_time(job.started_unix_ms, now_unix_ms),
                        format!("{:.2}s", job.elapsed_ms as f64 / 1000.),
                        job.local_reason.map_or_else(
                            || "—".into(),
                            |reason| {
                                if reason == crabfarm::proto::LocalReason::NotEligible {
                                    return format!("{reason:?}");
                                }
                                let kind = crabfarm::local_guidance::for_reason(reason).kind;
                                format!("{reason:?} · {}", kind.label())
                            },
                        ),
                    ]
                    .map(|s| text_editor::Content::with_text(&s)),
                });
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
                let decisions = crabfarm::local_guidance::ranked(&snapshot.counters);
                if !decisions.is_empty() {
                    heading(b, "Local decisions, largest first");
                    for decision in decisions {
                        note(b, decision.line());
                    }
                }
            }
            note(b, crabfarm::local_guidance::COVERAGE_NOTE);
            self.compose_compile_timings(b);
        } else {
            note(b, "No live counters available.");
        }
    }

    fn compose_compile_timings(&self, b: &mut Vec<Block>) {
        let s = &self.state;
        let destinations = [("Remote", "remote"), ("Local", "local")];
        let mut measured = [0u64; 2];
        heading(b, "Compile time by crate source size");
        for (size, label) in [
            ("small", "Under 64 KiB"),
            ("medium", "64 KiB to under 1 MiB"),
            ("1mib", "1 MiB to under 16 MiB"),
            ("16mib", "16 MiB to under 256 MiB"),
            ("256mib", "256 MiB to under 1 GiB"),
            ("1gib", "1 GiB to under 4 GiB"),
            ("4gib", "4 GiB to under 16 GiB"),
            ("16gib", "16 GiB and up"),
            // Older nodes can only report a single band above 1 MiB.
            ("large", "1 MiB and up (combined)"),
        ] {
            let mut counts = [0; 2];
            let details = std::array::from_fn::<_, 2, _>(|index| {
                let (name, destination) = destinations[index];
                let prefix = format!("compile_{destination}_source.{size}");
                let samples = s.counter(&format!("{prefix}.samples"));
                counts[index] = samples;
                if samples == 0 {
                    return format!("{name}: no samples");
                }
                let seconds = s.counter(&format!("{prefix}.ms")) as f64 / samples as f64 / 1000.;
                let bytes = s.counter(&format!("{prefix}.bytes")) as f64 / samples as f64;
                let size = if bytes >= (1 << 30) as f64 {
                    format!("{:.1} GiB", bytes / (1 << 30) as f64)
                } else if bytes >= (1 << 20) as f64 {
                    format!("{:.1} MiB", bytes / (1 << 20) as f64)
                } else {
                    format!("{:.1} KiB", bytes / 1024.)
                };
                let jobs = if samples == 1 { "job" } else { "jobs" };
                format!("{name}: {seconds:.2} s/job · {size} average · {samples} {jobs}")
            });
            if counts != [0, 0] {
                note(b, format!("{label}:\n{}\n{}", details[0], details[1]));
                for i in 0..measured.len() {
                    measured[i] += counts[i];
                }
            }
        }
        if measured == [0, 0] {
            note(b, "No successful jobs with measured source size yet.");
        }
        let missing = destinations
            .iter()
            .zip(measured)
            .filter_map(|((_, destination), measured)| {
                let count = s
                    .counter(&format!("compile_{destination}_samples"))
                    .saturating_sub(measured);
                let jobs = if count == 1 { "job" } else { "jobs" };
                (count > 0).then(|| format!("{count} {destination} {jobs}"))
            })
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            note(
                b,
                format!("Source size unavailable: {}", missing.join(" · ")),
            );
        }
        note(
            b,
            "Size estimates use Rust source files in the package. Averages include successful compiles only, and remote times include returned outputs.",
        );
    }
}

pub(in crate::dashboard) fn relative_start_time(started_unix_ms: u64, now_unix_ms: i128) -> String {
    let seconds = (now_unix_ms - i128::from(started_unix_ms)).max(0) / 1_000;
    let (major, unit, minor, minor_unit) = match seconds {
        0..60 => return format!("{seconds}s ago"),
        60..3_600 => (seconds / 60, "m", seconds % 60, "s"),
        3_600..86_400 => (seconds / 3_600, "h", seconds % 3_600 / 60, "m"),
        _ => (seconds / 86_400, "d", seconds % 86_400 / 3_600, "h"),
    };
    if minor == 0 {
        format!("{major}{unit} ago")
    } else {
        format!("{major}{unit}{minor}{minor_unit} ago")
    }
}

#[cfg(test)]
mod tests;
