//! Window chrome, navigation and modal composition.

use super::super::{Action, Dashboard, Message, Tab, style};
use super::canvas::NavIcon;
use crate::{
    model::AccentChoice,
    state::{Confirmation, Dialog},
};
use iced::{
    Color, Element, Length,
    widget::{self, Space, button, column, container, image, row, scrollable, text, text_editor},
    window,
};

// Share the embedded pixels and renderer handles across dashboard refreshes. The crab body is
// recolored from the selected main color while the seedling, eyes and transparency stay intact.
static BRAND_LOGOS: std::sync::LazyLock<[image::Handle; 16]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|index| {
        let choice = AccentChoice::ALL[index / 2];
        let dark = index % 2 == 1;
        image::Handle::from_rgba(64, 64, recolor_logo(style::accent_colors(choice, dark).0))
    })
});

fn brand_logo(choice: AccentChoice, dark: bool) -> image::Handle {
    let choice_index = AccentChoice::ALL
        .iter()
        .position(|candidate| *candidate == choice)
        .expect("every accent must have a logo variant");
    BRAND_LOGOS[choice_index * 2 + usize::from(dark)].clone()
}

fn recolor_logo(accent: Color) -> Vec<u8> {
    // The artwork's central fold is #c3501a. Preserve each fold's lightness relative
    // to this base, blending toward white for highlights and black for shadows.
    const BASE_LIGHTNESS: f32 = (195. + 26.) / 510.;
    let mut pixels = include_bytes!("../../../icons/crab-logo.rgba").to_vec();
    let target = accent.into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let [r, g, b, _] = pixel;
        // Warm, saturated pixels belong to the body. Keep neutral eyes and the
        // green seedling unchanged, including the existing antialiased edges.
        if *r > g.saturating_add(20) && *g > b.saturating_add(8) {
            let lightness = (f32::from(*r) + f32::from(*b)) / 510.;
            let difference = lightness - BASE_LIGHTNESS;
            let blend = if difference > 0. {
                difference / (1. - BASE_LIGHTNESS)
            } else {
                difference / BASE_LIGHTNESS
            };
            for (channel, accent_channel) in pixel[..3].iter_mut().zip(target) {
                let base = f32::from(accent_channel);
                *channel = if blend > 0. {
                    base + (255. - base) * blend
                } else {
                    base * (1. + blend)
                }
                .round() as u8;
            }
        }
    }
    pixels
}

impl Dashboard {
    pub(crate) fn view(&self, _: window::Id) -> Element<'_, Message> {
        let s = &self.state;
        let brand = row![
            image(brand_logo(s.accent, s.theme.is_dark(self.system_dark)))
                .width(34)
                .height(34),
            text("crabfarm").size(21).font(style::HEADING)
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);
        let mut nav = column![container(brand).padding([8, 4]), Space::new().height(4)].spacing(6);
        for tab in Tab::ALL {
            let selected = s.tab == tab;
            let mut control = button(
                row![
                    widget::canvas(NavIcon(tab, selected)).width(18).height(18),
                    text(tab.title()).size(style::BODY_SIZE).font(if selected {
                        style::HEADING
                    } else {
                        style::LABEL
                    })
                ]
                .spacing(12)
                .align_y(iced::Alignment::Center),
            )
            .padding([9, 12])
            .width(Length::Fill)
            .style(move |theme, status| {
                style::control(theme, status, style::Role::Navigation(selected))
            });
            let message = s.dialog.is_none().then_some(Message::Act(Action::Tab(tab)));
            if let Some(message) = &message {
                control = control.on_press(message.clone());
            }
            nav = nav.push(super::super::keyboard_button::wrap(
                control,
                format!("nav-{}", tab.title()),
                message,
            ));
        }
        let mut actions = column![].spacing(8);
        let mut add = |label, action| {
            let role = if matches!(action, Action::Confirm(_) | Action::NodeControl) {
                style::Role::Secondary
            } else {
                style::Role::Primary
            };
            let enabled = !s.busy && s.dialog.is_none();
            let mut control = button(text(label).size(style::LABEL_SIZE).font(style::LABEL))
                .padding([9, 12])
                .width(Length::Fill)
                .style(move |theme, status| {
                    // Iced defaults a rebuilt button to Disabled until its next redraw event.
                    // Use the action's availability so preference changes do not dim it.
                    let status = if !enabled {
                        button::Status::Disabled
                    } else if matches!(status, button::Status::Disabled) {
                        button::Status::Active
                    } else {
                        status
                    };
                    style::control(theme, status, role)
                });
            let message = enabled.then_some(Message::Act(action));
            if let Some(message) = &message {
                control = control.on_press(message.clone());
            }
            actions = std::mem::replace(&mut actions, column![]).push(
                super::super::keyboard_button::wrap(control, format!("sidebar-{label}"), message),
            );
        };
        if let Some(snapshot) = &s.snapshot {
            if !snapshot.in_farm {
                add("Create / join farm…", Action::Setup);
            } else if !snapshot.running {
                add("Start node", Action::Start);
            }
            if snapshot.running {
                add("Stop/Restart node", Action::NodeControl);
            }
        }
        let sidebar = container(
            column![
                scrollable(nav)
                    .height(Length::Fill)
                    .direction(scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new().width(6).scroller_width(6)
                    ))
                    .style(style::scroll),
                container(
                    text(if s.busy {
                        "Working…"
                    } else {
                        match &s.snapshot {
                            Some(snapshot) if snapshot.local.is_some() => "●  Node running",
                            Some(snapshot) if !snapshot.running => "○  Node stopped",
                            _ => "○  Node status unavailable",
                        }
                    })
                    .size(style::CAPTION_SIZE)
                )
                .padding([8, 4])
                .style(|theme| container::Style {
                    text_color: Some(
                        if !s.busy && s.snapshot.as_ref().is_some_and(|s| s.local.is_some()) {
                            style::colors(theme).success
                        } else {
                            style::colors(theme).muted
                        }
                    ),
                    ..Default::default()
                }),
                actions,
                text(concat!(
                    "v",
                    env!("CARGO_PKG_VERSION"),
                    " · ",
                    env!("CRABFARM_BUILD_CHANNEL")
                ))
                .size(11)
                .style(|theme| widget::text::Style {
                    color: Some(style::colors(theme).muted)
                })
            ]
            .spacing(12),
        )
        .width(200)
        .height(Length::Fill)
        .padding(14)
        .style(|theme| container::Style {
            background: Some(style::colors(theme).sidebar.into()),
            text_color: Some(style::colors(theme).text),
            ..Default::default()
        });
        let page_content: Element<'_, Message> = if s.tab == Tab::Settings {
            let header = container(self.render_blocks(&self.blocks[..2], false))
                .max_width(940)
                .padding(iced::Padding {
                    top: 24.,
                    right: 24.,
                    bottom: 16.,
                    left: 24.,
                })
                .center_x(Length::Fill);
            let body = scrollable(
                container(self.render_blocks_at(&self.blocks[2..], false, 2))
                    .max_width(940)
                    .padding(iced::Padding {
                        right: 24.,
                        bottom: 24.,
                        left: 24.,
                        ..iced::Padding::ZERO
                    })
                    .center_x(Length::Fill),
            )
            .height(Length::Fill)
            .id("dashboard-page-scroll")
            .on_scroll(Message::PageScrolled)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(6).scroller_width(6),
            ))
            .style(style::scroll);
            column![header, body].height(Length::Fill).into()
        } else {
            scrollable(
                container(self.render_blocks(&self.blocks, false))
                    .max_width(940)
                    .padding(24)
                    .center_x(Length::Fill),
            )
            .height(Length::Fill)
            .id("dashboard-page-scroll")
            .on_scroll(Message::PageScrolled)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(6).scroller_width(6),
            ))
            .style(style::scroll)
            .into()
        };
        let mut page_layers = widget::stack![page_content];
        if self.show_back_to_top {
            let action = Message::Act(Action::BackToTop);
            let control = button(
                text("↑  Back to top")
                    .size(style::LABEL_SIZE)
                    .font(style::LABEL),
            )
            .padding([10, 14])
            .style(|theme, status| style::control(theme, status, style::Role::Primary))
            .on_press(action.clone());
            let control =
                super::super::keyboard_button::wrap(control, "back-to-top".into(), Some(action));
            page_layers = page_layers.push(
                container(control)
                    .padding(20)
                    .align_right(Length::Fill)
                    .align_bottom(Length::Fill),
            );
        }
        let page = container(page_layers)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|theme| container::Style {
                background: Some(style::colors(theme).background.into()),
                text_color: Some(style::colors(theme).text),
                ..Default::default()
            });
        let mut status = text_editor(&self.status)
            .size(style::CAPTION_SIZE)
            .style(style::metadata)
            .height(Length::Shrink)
            .max_height(64);
        if s.dialog.is_none() {
            status = status.on_action(|a| Message::Text(usize::MAX, a));
        }
        let status_strip: Element<'_, Message> = if s.message.is_empty() {
            Space::new().height(0).into()
        } else {
            container(status)
                .padding([4, 14])
                .width(Length::Fill)
                .style(|theme| container::Style {
                    background: Some(style::colors(theme).surface.into()),
                    border: iced::Border {
                        color: style::colors(theme).line,
                        width: 1.,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .into()
        };
        let base: Element<'_, Message> =
            column![row![sidebar, page].height(Length::Fill), status_strip,]
                .height(Length::Fill)
                .into();
        if let Some(dialog) = s.dialog {
            let stopped = s.snapshot.as_ref().is_some_and(|s| !s.running);
            let label = match dialog {
                Dialog::Setup => "Create / join",
                Dialog::JoinFarm => "Continue…",
                Dialog::JoinFarmConfirm => "Leave and join",
                Dialog::ChangeCache => "Review change…",
                Dialog::ChangeCacheConfirm => "Change folder",
                Dialog::MigrationConfirm => "Migrate route",
                _ => "Confirm",
            };
            let mut controls = row![].spacing(10);
            let choices = if matches!(dialog, Dialog::NodeControl) {
                vec![
                    ("Stop", Action::Stop, style::Role::Danger),
                    ("Restart", Action::Restart, style::Role::Primary),
                ]
            } else if matches!(dialog, Dialog::Invite) {
                vec![]
            } else {
                let destructive = matches!(
                    dialog,
                    Dialog::JoinFarmConfirm
                        | Dialog::RouteEnable(false)
                        | Dialog::Confirm(
                            Confirmation::ClearCache
                                | Confirmation::RouteInstall(false)
                                | Confirmation::Startup(false)
                        )
                );
                vec![(
                    label,
                    Action::Submit,
                    if destructive {
                        style::Role::Danger
                    } else {
                        style::Role::Primary
                    },
                )]
            };
            for (label, action, role) in choices {
                let mut submit = button(text(label).size(style::LABEL_SIZE).font(style::LABEL))
                    .padding([10, 16])
                    .style(move |theme, status| style::control(theme, status, role));
                let migration_ready = !matches!(dialog, Dialog::MigrationConfirm)
                    || self.state.snapshot.as_ref().is_some_and(|snapshot| {
                        crabfarm::route::dispatcher_blocks_legacy(
                            &crabfarm::config::data_dir().unwrap_or_default(),
                        ) && snapshot.running
                    });
                let message = (!s.busy
                    && migration_ready
                    && (!matches!(
                        dialog,
                        Dialog::JoinFarm
                            | Dialog::JoinFarmConfirm
                            | Dialog::ChangeCache
                            | Dialog::ChangeCacheConfirm
                    ) || stopped))
                    .then_some(Message::Act(action));
                if let Some(message) = &message {
                    submit = submit.on_press(message.clone());
                }
                controls = controls.push(super::super::keyboard_button::wrap(
                    submit,
                    format!("submit-{label}"),
                    message,
                ));
            }
            controls = controls.push(super::super::keyboard_button::wrap(
                button(
                    text(if matches!(dialog, Dialog::Invite) {
                        "Done"
                    } else {
                        "Cancel"
                    })
                    .size(style::LABEL_SIZE)
                    .font(style::LABEL),
                )
                .padding([10, 16])
                .style(|theme, status| style::control(theme, status, style::Role::Secondary))
                .on_press(Message::Act(Action::CloseDialog)),
                "close-dialog".into(),
                Some(Message::Act(Action::CloseDialog)),
            ));
            let modal = container(
                column![
                    scrollable(self.render_blocks(&self.dialog_blocks, true))
                        .height(Length::Fill)
                        .direction(scrollable::Direction::Vertical(
                            scrollable::Scrollbar::new().width(6).scroller_width(6)
                        ))
                        .style(style::scroll),
                    row![Space::new().width(Length::Fill), controls]
                ]
                .spacing(12),
            )
            .padding(24)
            .width(if matches!(dialog, Dialog::Invite) {
                560
            } else {
                480
            })
            .height(Length::Fill)
            .max_height(match dialog {
                Dialog::Invite => 640,
                Dialog::NodeControl | Dialog::Confirm(_) => 260,
                Dialog::RouteEnable(_) => 340,
                Dialog::MigrationConfirm => 360,
                Dialog::JoinFarmConfirm => 360,
                Dialog::ChangeCache | Dialog::ChangeCacheConfirm => 480,
                _ => 480,
            })
            .style(style::modal);
            let overlay = container(modal)
                .padding(20)
                .center_x(Length::Fill)
                .center_y(Length::Fill);
            // Block background input without changing the page or sidebar brightness.
            widget::stack![
                super::super::keyboard_button::wrap(base, "modal-background".into(), None),
                widget::opaque(overlay)
            ]
            .into()
        } else {
            base
        }
    }
}

pub(super) fn page_description(tab: Tab) -> &'static str {
    match tab {
        Tab::Overview => "Your build farm, at a glance.",
        Tab::Machines => "Your machines, available capacity and connections.",
        Tab::Repositories => {
            "Manage Cargo routing for all worktrees of each repository on this machine."
        }
        Tab::Activity => "Follow builds, destinations and recent results.",
        Tab::Settings => "Appearance, builds, cache and startup.",
    }
}
