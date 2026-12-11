//! Navigation icons and activity chart canvas programs.

use super::super::{Message, Tab, style};
use crate::activity::Counts;
use iced::{Point, Rectangle, Size, Theme, mouse, widget};

pub(super) struct NavIcon(pub(super) Tab, pub(super) bool);
impl widget::canvas::Program<Message> for NavIcon {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<widget::canvas::Geometry> {
        use widget::canvas::{Path, Stroke};
        let mut frame = widget::canvas::Frame::new(renderer, bounds.size());
        // Use one icon design at both rail (18px) and page-title (24px) sizes.
        frame.scale(bounds.width.min(bounds.height) / 18.);
        let c = style::colors(theme);
        let stroke = Stroke::default()
            .with_color(if self.1 { c.accent } else { c.muted })
            .with_width(1.5);
        let rectangle = |x, y, w, h| Path::rectangle(iced::Point::new(x, y), iced::Size::new(w, h));
        match self.0 {
            Tab::Overview => {
                for (x, y) in [(2., 2.), (10., 2.), (2., 10.), (10., 10.)] {
                    frame.stroke(&rectangle(x, y, 5., 5.), stroke);
                }
            }
            Tab::Machines => {
                frame.stroke(&rectangle(1., 2., 16., 10.), stroke);
                frame.stroke(
                    &Path::line(iced::Point::new(9., 12.), iced::Point::new(9., 16.)),
                    stroke,
                );
                frame.stroke(
                    &Path::line(iced::Point::new(5., 16.), iced::Point::new(13., 16.)),
                    stroke,
                );
            }
            Tab::Activity => {
                let path = Path::new(|p| {
                    p.move_to(iced::Point::new(1., 10.));
                    for (x, y) in [(5., 10.), (7., 3.), (10., 15.), (13., 8.), (17., 8.)] {
                        p.line_to(iced::Point::new(x, y));
                    }
                });
                frame.stroke(&path, stroke);
            }
            Tab::Settings => {
                for (y, x) in [(4., 6.), (9., 12.), (14., 7.)] {
                    frame.stroke(
                        &Path::line(iced::Point::new(2., y), iced::Point::new(16., y)),
                        stroke,
                    );
                    frame.fill(&Path::circle(iced::Point::new(x, y), 2.5), c.sidebar);
                    frame.stroke(&Path::circle(iced::Point::new(x, y), 2.5), stroke);
                }
            }
            Tab::Repositories => {
                frame.stroke(&rectangle(1., 5., 16., 11.), stroke);
                frame.stroke(&rectangle(1., 2., 7., 3.), stroke);
            }
        }
        vec![frame.into_geometry()]
    }
}

pub(super) struct Chart(pub(super) [Option<Counts>; crate::activity::SAMPLES]);

impl Chart {
    fn peak(&self) -> f32 {
        self.0
            .iter()
            .flatten()
            .map(|c| c.local.max(c.remote).max(c.serving))
            .max()
            .unwrap_or(0)
            .max(1) as f32
    }

    fn hovered(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<usize> {
        let position = cursor.position_in(bounds)?;
        if bounds.width <= 0. || bounds.height <= 2. {
            return None;
        }
        let width = bounds.width / self.0.len() as f32;
        let index = (position.x / width) as usize;
        let counts = self.0.get(index).copied().flatten()?;
        if counts.total() == 0 {
            return None;
        }
        let height = (bounds.height - 2.)
            * counts.local.max(counts.remote).max(counts.serving) as f32
            / self.peak();
        (position.x < index as f32 * width + (width - 1.).max(1.)
            && position.y >= bounds.height - height)
            .then_some(index)
    }
}

fn tooltip_rows(counts: Counts) -> impl Iterator<Item = (&'static str, u64, style::Series)> {
    [
        ("Local", counts.local, style::Series::Local),
        ("Delegated", counts.remote, style::Series::Delegated),
        ("Serving", counts.serving, style::Series::Serving),
    ]
    .into_iter()
    .filter(|(_, count, _)| *count > 0)
}

impl widget::canvas::Program<Message> for Chart {
    type State = Option<usize>;

    fn update(
        &self,
        state: &mut Self::State,
        _: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<widget::Action<Message>> {
        let hovered = self.hovered(bounds, cursor);
        if *state != hovered {
            *state = hovered;
            Some(widget::Action::request_redraw())
        } else {
            None
        }
    }
    fn draw(
        &self,
        _: &Self::State,
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Vec<widget::canvas::Geometry> {
        let mut frame = widget::canvas::Frame::new(renderer, bounds.size());
        let palette = style::colors(theme);
        for fraction in [0.25, 0.5, 0.75, 1.] {
            let y = (bounds.height - 2.) * fraction;
            frame.stroke(
                &widget::canvas::Path::line(
                    iced::Point::new(0., y),
                    iced::Point::new(bounds.width, y),
                ),
                widget::canvas::Stroke::default()
                    .with_color(palette.line)
                    .with_width(1.),
            );
        }
        let peak = self.peak();
        let width = bounds.width / self.0.len() as f32;
        for (i, counts) in self.0.iter().enumerate() {
            if let Some(c) = counts {
                let series_width = (width - 1.).max(1.) / 3.;
                for (series_index, (count, color)) in [
                    (c.local, style::Series::Local.color(palette)),
                    (c.remote, style::Series::Delegated.color(palette)),
                    (c.serving, style::Series::Serving.color(palette)),
                ]
                .into_iter()
                .enumerate()
                {
                    let height = (bounds.height - 2.) * count as f32 / peak;
                    frame.fill_rectangle(
                        iced::Point::new(
                            i as f32 * width + series_index as f32 * series_width,
                            bounds.height - height,
                        ),
                        iced::Size::new(series_width, height),
                        color,
                    );
                }
                if c.total() == 0 {
                    frame.fill_rectangle(
                        iced::Point::new(i as f32 * width, bounds.height - 2.),
                        iced::Size::new((width - 1.).max(1.), 2.),
                        palette.muted,
                    );
                }
            }
        }
        if let Some(index) = self.hovered(bounds, cursor)
            && let Some(counts) = self.0[index]
        {
            let rows: Vec<_> = tooltip_rows(counts).collect();
            let tooltip_width = rows
                .iter()
                .map(|(label, count, _)| format!("{label}: {count}").len())
                .max()
                .unwrap_or(0) as f32
                * 7.
                + 30.;
            let tooltip_size = Size::new(
                tooltip_width.min(bounds.width),
                16. + rows.len() as f32 * 18.,
            );
            let bar_x = index as f32 * width;
            let x = if bar_x + width + 8. + tooltip_size.width <= bounds.width {
                bar_x + width + 8.
            } else {
                (bar_x - tooltip_size.width - 8.).max(0.)
            };
            let bar_y = bounds.height
                - (bounds.height - 2.) * counts.local.max(counts.remote).max(counts.serving) as f32
                    / peak;
            let position = Point::new(x, bar_y.min((bounds.height - tooltip_size.height).max(0.)));
            let background =
                widget::canvas::Path::rounded_rectangle(position, tooltip_size, 6.into());
            frame.fill(&background, palette.surface);
            frame.stroke(
                &background,
                widget::canvas::Stroke::default()
                    .with_color(palette.line)
                    .with_width(1.),
            );
            for (row, (label, count, series)) in rows.into_iter().enumerate() {
                let y = position.y + 8. + row as f32 * 18.;
                frame.fill_rectangle(
                    Point::new(x + 8., y + 5.),
                    Size::new(7., 7.),
                    series.color(palette),
                );
                frame.fill_text(widget::canvas::Text {
                    content: format!("{label}: {count}"),
                    position: Point::new(x + 22., y),
                    color: palette.text,
                    size: style::CAPTION_SIZE.into(),
                    font: style::BODY,
                    ..Default::default()
                });
            }
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests;
