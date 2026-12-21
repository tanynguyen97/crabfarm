//! Filtered, pageable activity metadata composition.

use super::super::dialogs::{heading, note};
use super::super::{Action, Block, Dashboard, Input, Message, style};
use super::pages::{buttons, local_time};
use crate::activity::{DestinationFilter, StatusFilter};
use iced::{
    Element, Length,
    widget::{button, pick_list, row, scrollable, text, text_editor, text_input},
};
use std::collections::{HashMap, HashSet};
use zeroize::Zeroizing;

const ACTIVITY_PAGE_SIZES: [usize; 5] = [20, 50, 100, 200, 500];
// A job row is 32px high, followed by the column's 4px spacing.
const ACTIVITY_ROW_EXTENT: f32 = 36.;
// Rows above the viewport also absorb the page header and filters.
const ACTIVITY_VIRTUAL_BUFFER: usize = 16;

// None identifies the selectable header. Entries stay cached while rows move out of view.
pub(crate) type ActivityCells = HashMap<Option<crabfarm::proto::JobId>, [text_editor::Content; 7]>;

impl Dashboard {
    pub(super) fn activity_filters(&self, interactive: bool) -> Element<'_, Message> {
        let mut search = text_input("Search crate or repo name", &self.search)
            .id("search")
            .size(style::BODY_SIZE)
            .padding([10, 12])
            .style(style::input)
            .width(230);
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

    pub(super) fn activity_page_size(&self, interactive: bool) -> Element<'_, Message> {
        let page_sizes = if interactive {
            &ACTIVITY_PAGE_SIZES[..]
        } else {
            &[]
        };
        let page_size = pick_list(page_sizes, Some(self.activity_page_size), |size| {
            Message::Act(Action::ActivityPageSize(size))
        })
        .text_size(style::BODY_SIZE)
        .font(style::BODY)
        .padding([10, 12])
        .width(100)
        .style(style::dropdown)
        .menu_style(style::dropdown_menu);
        row![
            text("Per page").size(style::BODY_SIZE).font(style::BODY),
            page_size
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .into()
    }

    pub(super) fn compose_activity(&self, b: &mut Vec<Block>, activity_cells: &mut ActivityCells) {
        let s = &self.state;
        if let Some(jobs) = s
            .snapshot
            .as_ref()
            .filter(|s| s.local.is_some())
            .and_then(|s| s.jobs.as_ref())
        {
            b.push(Block::ActivityFilters);
            let filtered = self.filters.apply(jobs, &self.search);
            let pages = filtered.len().div_ceil(self.activity_page_size).max(1);
            let index = self.activity_page.min(pages - 1);
            b.push(Block::ActivityPagination(text_editor::Content::with_text(
                &format!(
                    "Page {} of {pages} · {} of {} jobs · last 7 days · newest first",
                    index + 1,
                    filtered.len(),
                    jobs.len()
                ),
            )));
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
                cells: activity_cells.remove(&None).unwrap_or_else(|| {
                    [
                        "Repo",
                        "Crate",
                        "Destination",
                        "Status",
                        "Start time",
                        "Elapsed",
                        "Local reason",
                    ]
                    .map(text_editor::Content::with_text)
                }),
            });
            if filtered.is_empty() && !jobs.is_empty() {
                note(
                    b,
                    "No jobs match these filters. Clear filters to show all retained jobs.",
                );
            }
            let now_unix_ms = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
            let page_jobs: Vec<_> = filtered
                .into_iter()
                .skip(index * self.activity_page_size)
                .take(self.activity_page_size)
                .collect();
            let page_ids: HashSet<_> = page_jobs.iter().map(|job| Some(job.job_id)).collect();
            activity_cells.retain(|id, _| id.is_none() || page_ids.contains(id));
            // Virtualization requires the existing fixed-height row layout. Longer crate
            // names retain the wrapping path below, so their variable row heights stay exact.
            let can_virtualize = page_jobs.len() > 100
                && page_jobs
                    .iter()
                    .all(|job| job.crate_name.chars().count() <= 10);
            let (first_row, last_row) = if can_virtualize {
                let estimated_row = (self.activity_scroll_y / ACTIVITY_ROW_EXTENT) as usize;
                (
                    estimated_row
                        .saturating_sub(ACTIVITY_VIRTUAL_BUFFER)
                        .min(page_jobs.len()),
                    (estimated_row + 24 + ACTIVITY_VIRTUAL_BUFFER).min(page_jobs.len()),
                )
            } else {
                (0, page_jobs.len())
            };
            if first_row > 0 {
                b.push(Block::ActivitySpacer {
                    height: first_row as f32 * ACTIVITY_ROW_EXTENT,
                });
            }
            for job in page_jobs.iter().skip(first_row).take(last_row - first_row) {
                let elapsed_ms = if matches!(
                    job.state,
                    crabfarm::proto::JobState::Queued | crabfarm::proto::JobState::Running
                ) {
                    now_unix_ms
                        .saturating_sub(i128::from(job.started_unix_ms))
                        .max(0) as u64
                } else {
                    job.elapsed_ms
                };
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
                let values = [
                    job.repo_name.clone().unwrap_or_else(|| "-".into()),
                    job.crate_name.clone(),
                    destination,
                    format!("{:?}", job.state),
                    relative_start_time(job.started_unix_ms, now_unix_ms),
                    format!("{:.2}s", elapsed_ms as f64 / 1000.),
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
                ];
                let cells = if let Some(mut previous) = activity_cells.remove(&Some(job.job_id)) {
                    for (cell, value) in previous.iter_mut().zip(values) {
                        if cell.text() != value {
                            *cell = text_editor::Content::with_text(&value);
                        }
                    }
                    previous
                } else {
                    values.map(|value| text_editor::Content::with_text(&value))
                };
                b.push(Block::JobRow {
                    id: Some(job.job_id),
                    started_at: Some(local_time(job.started_unix_ms / 1000)),
                    cells,
                });
            }
            if last_row < page_jobs.len() {
                b.push(Block::ActivitySpacer {
                    height: (page_jobs.len() - last_row) as f32 * ACTIVITY_ROW_EXTENT,
                });
            }
            if jobs.is_empty() {
                note(b, "No jobs retained from the last seven days.");
            }
        } else {
            note(
                b,
                if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
                    "Job history is not available yet. It refreshes while Activity is focused."
                } else {
                    "No live job history available. A node update/restart may be required."
                },
            );
        }
        if s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
            if let Some(snapshot) = &s.snapshot {
                let decisions = crabfarm::local_guidance::ranked(&snapshot.counters);
                if !decisions.is_empty() {
                    heading(b, "Local decisions");
                    note(b, "Since node restart · ordered by number of decisions");
                    b.push(Block::LocalDecisions(decisions));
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
        use super::compile_chart::{CompileChart, DESTINATIONS};
        heading(b, "Compile time by crate source size");
        note(
            b,
            "Remote: sent to peers · Local: own compiles · Serving: compiled on this machine for peers",
        );
        let chart = CompileChart::new(s);
        let measured = chart.measured;
        b.push(Block::CompileChart(chart));
        if measured == [0, 0, 0] {
            note(b, "No successful jobs with measured source size yet.");
        }
        let missing = DESTINATIONS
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
            "Since node restart · Successful compiles only · Remote and Serving include output delivery. Hover bars for average source size.",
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
