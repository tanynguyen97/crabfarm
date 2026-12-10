//! Successful compile comparisons; every bar uses the same seconds-per-job scale.
use super::super::{Message, style};
use crate::state::State;
use iced::{
    Element, Length,
    widget::{column, container, progress_bar, row, text, tooltip},
};

pub(in crate::dashboard) const DESTINATIONS: [(&str, &str); 3] = [
    ("Remote", "remote"),
    ("Local", "local"),
    ("Serving", "serving"),
];

#[derive(Clone, Copy, Default)]
pub(crate) struct Sample {
    pub jobs: u64,
    pub ms: u64,
    pub bytes: u64,
}

impl Sample {
    pub fn seconds(self) -> f32 {
        if self.jobs == 0 {
            0.
        } else {
            self.ms as f32 / self.jobs as f32 / 1000.
        }
    }

    pub fn detail(self, name: &str) -> String {
        if self.jobs == 0 {
            return format!("{name}: no samples");
        }
        let bytes = self.bytes as f64 / self.jobs as f64;
        let size = if bytes >= (1u64 << 30) as f64 {
            format!("{:.1} GiB", bytes / (1u64 << 30) as f64)
        } else if bytes >= (1 << 20) as f64 {
            format!("{:.1} MiB", bytes / (1 << 20) as f64)
        } else {
            format!("{:.1} KiB", bytes / 1024.)
        };
        let jobs = if self.jobs == 1 { "job" } else { "jobs" };
        format!(
            "{name}: {:.2} s/job · {size} average · {} {jobs}",
            self.seconds(),
            self.jobs
        )
    }
}

pub(crate) struct Band {
    pub label: &'static str,
    pub samples: [Sample; 3],
}

pub(crate) struct CompileChart {
    pub bands: Vec<Band>,
    pub measured: [u64; 3],
}

impl CompileChart {
    pub fn new(state: &State) -> Self {
        let mut bands = Vec::new();
        let mut measured = [0u64; 3];
        for (keys, label) in [
            (&["small"][..], "Under 64 KiB"),
            (&["medium"][..], "64 KiB to under 1 MiB"),
            (&["1mib"][..], "1 MiB to under 16 MiB"),
            (&["16mib"][..], "16 MiB to under 256 MiB"),
            (&["256mib", "1gib", "4gib", "16gib"][..], "256 MiB+"),
            (&["large"][..], "1 MiB+ (older node, combined)"),
        ] {
            let samples = std::array::from_fn(|index| {
                let mut sample = Sample::default();
                for key in keys {
                    let prefix = format!("compile_{}_source.{key}", DESTINATIONS[index].1);
                    sample.jobs = sample
                        .jobs
                        .saturating_add(state.counter(&format!("{prefix}.samples")));
                    sample.ms = sample
                        .ms
                        .saturating_add(state.counter(&format!("{prefix}.ms")));
                    sample.bytes = sample
                        .bytes
                        .saturating_add(state.counter(&format!("{prefix}.bytes")));
                }
                measured[index] = measured[index].saturating_add(sample.jobs);
                sample
            });
            if keys != ["large"] || samples.iter().any(|sample| sample.jobs > 0) {
                bands.push(Band { label, samples });
            }
        }
        Self { bands, measured }
    }

    pub fn peak(&self) -> f32 {
        self.bands
            .iter()
            .flat_map(|band| band.samples)
            .map(Sample::seconds)
            .fold(0.01, f32::max)
    }
}

pub(in crate::dashboard) fn view(chart: &CompileChart) -> Element<'_, Message> {
    let peak = chart.peak();
    let mut content = column![
        text("Average seconds per successful job · shared scale")
            .size(style::CAPTION_SIZE)
            .style(|theme| iced::widget::text::Style {
                color: Some(style::colors(theme).muted)
            })
    ]
    .spacing(16);
    content = content.push(
        row![
            text("").width(58),
            row![
                text("0 s"),
                iced::widget::Space::new().width(Length::Fill),
                text(format!("{peak:.2} s"))
            ]
            .width(Length::Fill),
            text("").width(145),
        ]
        .spacing(10),
    );
    for band in &chart.bands {
        let mut group =
            column![text(band.label).size(style::LABEL_SIZE).font(style::LABEL)].spacing(4);
        for (index, (name, _)) in DESTINATIONS.iter().enumerate() {
            if chart.measured[index] == 0 {
                continue;
            }
            let sample = band.samples[index];
            let series = [
                style::Series::Delegated,
                style::Series::Local,
                style::Series::Serving,
            ][index];
            let bar = progress_bar(0.0..=peak, sample.seconds())
                .girth(8)
                .style(move |theme| {
                    let colors = style::colors(theme);
                    iced::widget::progress_bar::Style {
                        background: colors.line.into(),
                        bar: series.color(colors).into(),
                        border: iced::Border {
                            radius: 4.into(),
                            ..Default::default()
                        },
                    }
                });
            let value = if sample.jobs == 0 {
                "No samples".into()
            } else {
                format!(
                    "{:.2} s · {} {}",
                    sample.seconds(),
                    sample.jobs,
                    if sample.jobs == 1 { "job" } else { "jobs" }
                )
            };
            let detail = container(text(sample.detail(name)).size(style::CAPTION_SIZE))
                .padding(10)
                .style(style::card);
            group = group.push(tooltip(
                row![
                    text(*name).size(style::CAPTION_SIZE).width(58),
                    bar,
                    text(value).size(style::CAPTION_SIZE).width(145),
                ]
                .spacing(10)
                .align_y(iced::Alignment::Center),
                detail,
                tooltip::Position::Top,
            ));
        }
        if band.samples.iter().all(|sample| sample.jobs == 0) {
            // Empty buckets remain visible, including 256 MiB+.
            group = column![
                text(band.label).size(style::LABEL_SIZE).font(style::LABEL),
                text("No samples").size(style::CAPTION_SIZE)
            ]
            .spacing(4);
        }
        content = content.push(group);
    }
    content.into()
}
