//! Navigation icons and activity chart canvas programs.

use super::super::{Message, Tab, style};
use iced::{Theme, widget};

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
            Tab::Cache => {
                for y in [2., 7., 12.] {
                    frame.stroke(&rectangle(2., y, 14., 4.), stroke);
                }
            }
            Tab::Projects => {
                frame.stroke(&rectangle(2., 5., 14., 11.), stroke);
                frame.stroke(&rectangle(2., 2., 6., 3.), stroke);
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
        }
        vec![frame.into_geometry()]
    }
}

pub(super) struct Chart(pub(super) [Option<crate::activity::Counts>; crate::activity::SAMPLES]);
impl widget::canvas::Program<Message> for Chart {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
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
        let peak = self
            .0
            .iter()
            .flatten()
            .map(|c| c.total())
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        let width = bounds.width / self.0.len() as f32;
        for (i, counts) in self.0.iter().enumerate() {
            if let Some(c) = counts {
                let mut y = bounds.height;
                for (count, color) in [
                    (c.local, style::Series::Local.color(palette)),
                    (c.remote, style::Series::Delegated.color(palette)),
                    (c.serving, style::Series::Serving.color(palette)),
                ] {
                    let height = (bounds.height - 2.) * count as f32 / peak;
                    y -= height;
                    frame.fill_rectangle(
                        iced::Point::new(i as f32 * width, y),
                        iced::Size::new((width - 1.).max(1.), height),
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
        vec![frame.into_geometry()]
    }
}
