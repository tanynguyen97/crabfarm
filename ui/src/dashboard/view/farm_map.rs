//! Responsive farm diagram with uniform tiles and subtle owner emphasis.
use super::super::{MachineRole, Message, style};
use iced::{
    Element, Length, Point, Theme,
    widget::{self, column, container, row, text, tooltip},
};

pub(crate) struct FarmMachine {
    pub name: String,
    pub role: MachineRole,
    pub local: bool,
    pub connection: &'static str,
}

pub(super) fn view(machines: &[FarmMachine]) -> Element<'_, Message> {
    let mut peers = row![].spacing(12).align_y(iced::Alignment::End);
    for machine in machines {
        let role = machine.role;
        let name = if machine.name.is_empty() {
            "This machine"
        } else {
            &machine.name
        };
        let node = container(
            column![
                tooltip(
                    container(
                        text(name)
                            .font(style::HEADING)
                            .size(style::BODY_SIZE)
                            .line_height(iced::Pixels(18.))
                            .wrapping(widget::text::Wrapping::WordOrGlyph),
                    )
                    .width(Length::Fill)
                    .height(36)
                    .clip(true),
                    text(name).size(style::BODY_SIZE),
                    tooltip::Position::Bottom,
                )
                .padding(8)
                .style(style::card),
                text(role.label())
                    .size(style::CAPTION_SIZE)
                    .line_height(iced::Pixels(16.))
                    .width(Length::Fill)
                    .height(32),
                text(if machine.local {
                    format!("This machine · {}", machine.connection)
                } else {
                    machine.connection.into()
                })
                .size(style::CAPTION_SIZE)
                .line_height(iced::Pixels(16.))
                .width(Length::Fill)
                .height(32),
            ]
            .spacing(5),
        )
        // Two lines for each field keep every tile and connector aligned.
        .padding(12)
        .width(166)
        .style(move |theme| {
            let (fill, foreground, outline) = if role == MachineRole::Owner {
                let c = style::colors(theme);
                (c.accent_soft, c.text, c.accent)
            } else {
                style::machine_colors(theme, role)
            };
            container::Style {
                text_color: Some(foreground),
                background: Some(fill.into()),
                border: iced::Border {
                    color: outline,
                    width: 1.,
                    radius: 8.into(),
                },
                ..Default::default()
            }
        });
        peers = peers.push(
            column![
                node,
                widget::canvas(Connector(machine.connection == "Connected"))
                    .width(166)
                    .height(24),
            ]
            .align_x(iced::Alignment::Center),
        );
    }
    column![
        peers.wrap().vertical_spacing(8),
        container(
            text(
                if machines
                    .first()
                    .is_some_and(|machine| machine.role == MachineRole::NoFarm)
                {
                    "Create or join a farm to share builds"
                } else {
                    "Shared farm · peer-to-peer builds"
                }
            )
            .size(style::LABEL_SIZE)
            .font(style::LABEL)
        )
        .padding([10, 12])
        .width(Length::Fill)
        .style(|theme| {
            let c = style::colors(theme);
            container::Style {
                text_color: Some(c.text),
                background: Some(c.secondary_soft.into()),
                border: iced::Border {
                    color: c.line,
                    width: 1.,
                    radius: 8.into(),
                },
                ..Default::default()
            }
        }),
    ]
    .into()
}

struct Connector(bool);
impl widget::canvas::Program<Message> for Connector {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<widget::canvas::Geometry> {
        use widget::canvas::{Frame, Path, Stroke};
        let mut frame = Frame::new(renderer, bounds.size());
        let c = style::colors(theme);
        let stroke = Stroke::default()
            .with_color(if self.0 { c.secondary } else { c.line })
            .with_width(1.5);
        let x = bounds.width / 2.;
        if self.0 {
            frame.stroke(
                &Path::line(Point::new(x, 0.), Point::new(x, bounds.height)),
                stroke,
            );
            for (y, direction) in [(4., 1.), (bounds.height - 4., -1.)] {
                frame.stroke(
                    &Path::new(|p| {
                        p.move_to(Point::new(x - 4., y + direction * 4.));
                        p.line_to(Point::new(x, y));
                        p.line_to(Point::new(x + 4., y + direction * 4.));
                    }),
                    stroke,
                );
            }
        } else {
            for y in [0., 8., 16.] {
                frame.stroke(&Path::line(Point::new(x, y), Point::new(x, y + 4.)), stroke);
            }
        }
        vec![frame.into_geometry()]
    }
}
