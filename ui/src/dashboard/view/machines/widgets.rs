use super::{CompileTest, Metric, Tone};
use crate::dashboard::{Message, keyboard_button, style};
use iced::{
    Element, Length, Theme,
    widget::{self, button, column, container, row, text, tooltip},
};

pub(in crate::dashboard) fn tone_color(theme: &Theme, tone: Tone) -> iced::Color {
    let c = style::colors(theme);
    match tone {
        Tone::Neutral => c.muted,
        Tone::Success => c.success,
        Tone::Attention => c.danger,
    }
}

pub(in crate::dashboard) fn metrics(values: &[Metric]) -> Element<'_, Message> {
    let mut items = row![].spacing(12);
    for metric in values {
        let mut body = column![
            text(metric.label)
                .font(style::LABEL)
                .size(style::CAPTION_SIZE)
                .style(|theme| widget::text::Style {
                    color: Some(style::colors(theme).muted)
                }),
            text(&metric.value).font(style::HEADING).size(26),
        ]
        .spacing(5);
        if let Some((busy, total)) = metric.usage {
            body = body.push(
                widget::progress_bar(0.0..=total.max(1) as f32, busy.min(total) as f32)
                    .girth(4)
                    .style(|theme| {
                        let c = style::colors(theme);
                        widget::progress_bar::Style {
                            background: c.line.into(),
                            bar: c.accent.into(),
                            border: iced::Border {
                                radius: 2.into(),
                                ..Default::default()
                            },
                        }
                    }),
            );
        }
        body = body.push(
            text(&metric.detail)
                .size(style::CAPTION_SIZE)
                .style(|theme| widget::text::Style {
                    color: Some(style::colors(theme).muted),
                }),
        );
        items = items.push(container(body).width(156).padding([8, 0]));
    }
    items.wrap().vertical_spacing(4).into()
}

pub(in crate::dashboard) fn test<'a>(
    value: &'a CompileTest,
    interactive: bool,
) -> Element<'a, Message> {
    let tone = value.tone;
    let mut body = column![
        tooltip(
            text(&value.title)
                .font(style::LABEL)
                .size(style::LABEL_SIZE)
                .wrapping(widget::text::Wrapping::WordOrGlyph),
            text("Each direction checks a tiny remote Rust compile and verifies the returned metadata. Tests use a serving slot, require a matching compiler and the source host target on the destination, and stop after 90 seconds.")
                .size(style::CAPTION_SIZE),
            tooltip::Position::Top,
        ),
        text(&value.detail)
            .size(style::CAPTION_SIZE)
            .style(|theme| widget::text::Style {
                color: Some(style::colors(theme).muted)
            }),
    ]
    .spacing(6)
    .width(Length::Fill);
    if let Some(result) = &value.result {
        body = body.push(text(result).size(style::CAPTION_SIZE).style(move |theme| {
            widget::text::Style {
                color: Some(tone_color(theme, tone)),
            }
        }));
    }
    let label = if value.running {
        "Testing…"
    } else if value.result.is_some() {
        "Test again"
    } else {
        "Run test"
    };
    let message = (value.enabled && interactive).then_some(Message::Act(value.action));
    let mut control = button(text(label).size(style::LABEL_SIZE).font(style::LABEL))
        .padding([7, 12])
        .style(|theme, status| style::control(theme, status, style::Role::Secondary));
    if let Some(message) = &message {
        control = control.on_press(message.clone());
    }
    let crate::dashboard::Action::MachineTest(peer, reverse) = value.action else {
        unreachable!("compile test action")
    };
    let control = keyboard_button::wrap(
        control,
        format!("machine-test-{}-{reverse}", peer.to_hex()),
        message,
    );
    // Reserve room for the action; long machine names wrap inside the remaining space.
    container(
        row![container(body).width(Length::Fill), control]
            .spacing(12)
            .align_y(iced::Alignment::Center),
    )
    .padding(12)
    .width(Length::Fill)
    .style(move |theme| {
        let c = style::colors(theme);
        container::Style {
            background: Some(c.secondary_soft.into()),
            border: iced::Border {
                color: c.line,
                width: 1.,
                radius: 8.into(),
            },
            ..Default::default()
        }
    })
    .into()
}
