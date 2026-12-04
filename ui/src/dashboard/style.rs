//! Presentation tokens shared by every page, control and dialog.
use iced::{
    Border, Color, Theme, Vector,
    widget::{button, container, scrollable, text_editor, text_input},
};

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub background: Color,
    pub surface: Color,
    pub sidebar: Color,
    pub text: Color,
    pub muted: Color,
    pub line: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub primary_fill: Color,
    pub secondary: Color,
    pub secondary_soft: Color,
    pub danger: Color,
}

pub(super) fn colors(theme: &Theme) -> Colors {
    let dark = theme.palette().background.r < 0.5;
    if dark {
        Colors {
            background: Color::from_rgb8(20, 24, 30),
            surface: Color::from_rgb8(29, 34, 42),
            sidebar: Color::from_rgb8(24, 28, 35),
            text: Color::from_rgb8(232, 237, 243),
            muted: Color::from_rgb8(159, 171, 187),
            line: Color::from_rgb8(49, 58, 70),
            accent: Color::from_rgb8(255, 169, 83),
            accent_soft: Color::from_rgb8(68, 43, 24),
            primary_fill: Color::from_rgb8(255, 155, 66),
            // Neutral secondary controls keep orange as the only accent.
            secondary: Color::from_rgb8(174, 185, 198),
            secondary_soft: Color::from_rgb8(57, 67, 79),
            danger: Color::from_rgb8(245, 151, 151),
        }
    } else {
        Colors {
            background: Color::from_rgb8(245, 247, 250),
            surface: Color::WHITE,
            sidebar: Color::from_rgb8(239, 243, 247),
            text: Color::BLACK,
            muted: Color::from_rgb8(94, 110, 129),
            line: Color::from_rgb8(220, 227, 235),
            accent: Color::from_rgb8(156, 65, 0),
            accent_soft: Color::from_rgb8(255, 232, 209),
            primary_fill: Color::from_rgb8(255, 155, 66),
            secondary: Color::from_rgb8(91, 105, 122),
            secondary_soft: Color::from_rgb8(232, 237, 242),
            danger: Color::from_rgb8(175, 49, 58),
        }
    }
}

fn border(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: 1.,
        radius: radius.into(),
    }
}

pub(super) fn card(theme: &Theme) -> container::Style {
    let c = colors(theme);
    container::Style {
        background: Some(c.surface.into()),
        text_color: Some(c.text),
        border: border(c.line, 12.),
        ..Default::default()
    }
}

pub(super) fn modal(theme: &Theme) -> container::Style {
    container::Style {
        shadow: iced::Shadow {
            color: Color::from_rgba(0., 0., 0., 0.18),
            offset: Vector::new(0., 12.),
            blur_radius: 32.,
        },
        border: border(colors(theme).line, 16.),
        ..card(theme)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Role {
    Primary,
    Secondary,
    Danger,
    Choice(bool),
    Navigation(bool),
}

pub(super) fn control(theme: &Theme, status: button::Status, role: Role) -> button::Style {
    let c = colors(theme);
    let (background, foreground, outline) = match role {
        Role::Primary => (c.primary_fill, Color::BLACK, c.accent),
        Role::Danger => (c.surface, c.danger, c.line),
        Role::Secondary => (c.secondary_soft, c.text, c.secondary),
        Role::Choice(true) => (c.secondary_soft, c.text, c.secondary),
        Role::Navigation(true) => (c.accent_soft, c.text, Color::TRANSPARENT),
        Role::Choice(false) => (c.surface, c.muted, c.line),
        Role::Navigation(false) => (Color::TRANSPARENT, c.muted, Color::TRANSPARENT),
    };
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    // Orange primary fills retain black labels in both themes, including hover.
    let hover_tint = if matches!(role, Role::Primary) {
        Color::BLACK
    } else {
        background
    };
    let mut style = button::Style {
        background: Some(
            if hovered {
                Color {
                    r: background.r * 0.8 + hover_tint.r * 0.2,
                    g: background.g * 0.8 + hover_tint.g * 0.2,
                    b: background.b * 0.8 + hover_tint.b * 0.2,
                    a: background.a,
                }
            } else {
                background
            }
            .into(),
        ),
        text_color: foreground,
        border: border(
            if hovered {
                if matches!(role, Role::Secondary | Role::Choice(_)) {
                    c.secondary
                } else {
                    c.accent
                }
            } else {
                outline
            },
            7.,
        ),
        ..Default::default()
    };
    if matches!(status, button::Status::Disabled) {
        style.text_color = c.muted.scale_alpha(0.65);
        style.background = Some(c.sidebar.into());
        style.border.color = c.line;
    }
    style
}

pub(super) fn metadata(theme: &Theme, _: text_editor::Status) -> text_editor::Style {
    let c = colors(theme);
    text_editor::Style {
        background: Color::TRANSPARENT.into(),
        border: Border::default(),
        value: c.text,
        placeholder: c.muted,
        selection: c.accent_soft,
    }
}

pub(super) fn input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let c = colors(theme);
    text_input::Style {
        background: c.surface.into(),
        border: border(
            if matches!(status, text_input::Status::Focused { .. }) {
                c.accent
            } else {
                c.line
            },
            7.,
        ),
        icon: c.muted,
        placeholder: c.muted,
        value: c.text,
        selection: c.accent_soft,
    }
}

pub(super) fn scroll(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let c = colors(theme);
    let (horizontal_disabled, vertical_disabled, horizontal_active, vertical_active) = match status
    {
        scrollable::Status::Active {
            is_horizontal_scrollbar_disabled: h,
            is_vertical_scrollbar_disabled: v,
        } => (h, v, false, false),
        scrollable::Status::Hovered {
            is_horizontal_scrollbar_disabled: h,
            is_vertical_scrollbar_disabled: v,
            is_horizontal_scrollbar_hovered: ha,
            is_vertical_scrollbar_hovered: va,
        } => (h, v, ha, va),
        scrollable::Status::Dragged {
            is_horizontal_scrollbar_disabled: h,
            is_vertical_scrollbar_disabled: v,
            is_horizontal_scrollbar_dragged: ha,
            is_vertical_scrollbar_dragged: va,
        } => (h, v, ha, va),
    };
    let rail = |disabled, active| scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: if disabled {
                Color::TRANSPARENT
            } else if active {
                c.accent
            } else {
                c.muted.scale_alpha(0.55)
            }
            .into(),
            border: Border {
                radius: 4.into(),
                ..Default::default()
            },
        },
    };
    scrollable::Style {
        vertical_rail: rail(vertical_disabled, vertical_active),
        horizontal_rail: rail(horizontal_disabled, horizontal_active),
        ..scrollable::default(theme, status)
    }
}

#[cfg(test)]
mod tests;
