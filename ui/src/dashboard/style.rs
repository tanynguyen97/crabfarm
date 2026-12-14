//! Presentation tokens shared by every page, control and dialog.
use crate::model::AccentChoice;
use iced::{
    Border, Color, Font, Theme,
    widget::{button, container, overlay::menu, pick_list, scrollable, text_editor, text_input},
};

// Bundled static weights avoid system-font substitution across platforms.
pub(super) const BODY: Font = Font::with_name("Inter");
pub(super) const LABEL: Font = Font {
    weight: iced::font::Weight::Medium,
    ..BODY
};
pub(super) const HEADING: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..BODY
};
pub(super) const BODY_SIZE: f32 = 14.;
pub(super) const LABEL_SIZE: f32 = 13.;
pub(super) const CAPTION_SIZE: f32 = 12.;
pub(super) const HEADING_SIZE: f32 = 18.;
pub(super) const SUBHEADING_SIZE: f32 = 16.;
pub(super) const TITLE_SIZE: f32 = 28.;
pub(super) const FONTS: [&[u8]; 3] = [
    include_bytes!("../../fonts/Inter-Regular.ttf"),
    include_bytes!("../../fonts/Inter-Medium.ttf"),
    include_bytes!("../../fonts/Inter-SemiBold.ttf"),
];

pub(crate) fn settings() -> iced::Settings {
    iced::Settings {
        fonts: FONTS.into_iter().map(std::borrow::Cow::Borrowed).collect(),
        default_font: BODY,
        default_text_size: iced::Pixels(BODY_SIZE),
        ..Default::default()
    }
}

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
    pub on_primary: Color,
    pub local: Color,
    pub delegated: Color,
    pub serving: Color,
    pub secondary: Color,
    pub secondary_soft: Color,
    pub danger: Color,
    pub success: Color,
    pub arrival: Color,
}

// The custom theme carries the accent through iced's widget and canvas APIs.
pub(super) fn theme(choice: AccentChoice, dark: bool) -> Theme {
    let (accent, _) = accent_colors(choice, dark);
    Theme::custom(
        format!(
            "crabfarm {} {}",
            choice.label(),
            if dark { "dark" } else { "light" }
        ),
        iced::theme::Palette {
            primary: accent,
            ..if dark {
                Theme::Dark.palette()
            } else {
                Theme::Light.palette()
            }
        },
    )
}

pub(super) fn accent_colors(choice: AccentChoice, dark: bool) -> (Color, Color) {
    let (accent, soft) = match (choice, dark) {
        (AccentChoice::Orange, false) => ((180, 60, 10), (255, 247, 237)),
        (AccentChoice::Orange, true) => ((253, 186, 116), (63, 38, 25)),
        (AccentChoice::Blue, false) => ((29, 78, 216), (219, 234, 254)),
        (AccentChoice::Blue, true) => ((147, 197, 253), (29, 43, 66)),
        (AccentChoice::Teal, false) => ((15, 106, 99), (204, 251, 241)),
        (AccentChoice::Teal, true) => ((94, 234, 212), (22, 49, 48)),
        (AccentChoice::Violet, false) => ((109, 40, 217), (237, 233, 254)),
        (AccentChoice::Violet, true) => ((196, 181, 253), (46, 36, 67)),
        (AccentChoice::Red, false) => ((185, 28, 28), (254, 226, 226)),
        (AccentChoice::Red, true) => ((252, 165, 165), (69, 29, 32)),
        (AccentChoice::Green, false) => ((21, 110, 54), (220, 252, 231)),
        (AccentChoice::Green, true) => ((134, 239, 172), (20, 48, 32)),
        (AccentChoice::Pink, false) => ((157, 19, 76), (252, 231, 243)),
        (AccentChoice::Pink, true) => ((244, 114, 182), (66, 28, 49)),
        (AccentChoice::Gold, false) => ((133, 77, 14), (254, 249, 195)),
        (AccentChoice::Gold, true) => ((253, 224, 71), (70, 56, 18)),
    };
    (
        Color::from_rgb8(accent.0, accent.1, accent.2),
        Color::from_rgb8(soft.0, soft.1, soft.2),
    )
}

pub(super) fn colors(theme: &Theme) -> Colors {
    let dark = theme.palette().background.r < 0.5;
    let choice = if matches!(theme, Theme::Custom(_)) {
        AccentChoice::ALL
            .into_iter()
            .find(|choice| accent_colors(*choice, dark).0 == theme.palette().primary)
            .unwrap_or_default()
    } else {
        AccentChoice::default()
    };
    let (accent, accent_soft) = accent_colors(choice, dark);
    if dark {
        Colors {
            background: Color::from_rgb8(17, 19, 26),
            surface: Color::from_rgb8(26, 29, 39),
            sidebar: Color::from_rgb8(21, 24, 33),
            text: Color::from_rgb8(238, 240, 246),
            muted: Color::from_rgb8(166, 174, 193),
            line: Color::from_rgb8(49, 55, 71),
            accent,
            accent_soft,
            primary_fill: accent,
            on_primary: Color::from_rgb8(23, 27, 46),
            local: Color::from_rgb8(96, 165, 250),
            delegated: Color::from_rgb8(45, 212, 191),
            serving: Color::from_rgb8(251, 191, 36),
            secondary: Color::from_rgb8(102, 114, 140),
            secondary_soft: Color::from_rgb8(36, 41, 55),
            danger: Color::from_rgb8(251, 146, 160),
            success: Color::from_rgb8(74, 222, 128),
            arrival: Color::from_rgb8(96, 165, 250),
        }
    } else {
        Colors {
            background: Color::from_rgb8(247, 248, 252),
            surface: Color::WHITE,
            sidebar: Color::from_rgb8(240, 242, 248),
            text: Color::from_rgb8(30, 35, 51),
            muted: Color::from_rgb8(96, 106, 128),
            line: Color::from_rgb8(222, 227, 238),
            accent,
            accent_soft,
            primary_fill: accent,
            on_primary: Color::WHITE,
            local: Color::from_rgb8(37, 99, 235),
            delegated: Color::from_rgb8(13, 148, 136),
            serving: Color::from_rgb8(217, 119, 6),
            secondary: Color::from_rgb8(128, 139, 161),
            secondary_soft: Color::from_rgb8(242, 244, 249),
            danger: Color::from_rgb8(190, 18, 60),
            success: Color::from_rgb8(21, 124, 59),
            arrival: Color::from_rgb8(37, 99, 235),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Series {
    Local,
    Delegated,
    Serving,
}

impl Series {
    pub(super) fn color(self, c: Colors) -> Color {
        match self {
            Self::Local => c.local,
            Self::Delegated => c.delegated,
            Self::Serving => c.serving,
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
        border: border(colors(theme).line, 16.),
        ..card(theme)
    }
}

#[derive(Clone, Copy, Debug)]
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
        Role::Primary => (c.primary_fill, c.on_primary, c.primary_fill),
        Role::Danger => (c.surface, c.danger, c.line),
        Role::Secondary => (c.secondary_soft, c.text, c.line),
        Role::Choice(true) | Role::Navigation(true) => (c.accent_soft, c.accent, c.accent_soft),
        Role::Choice(false) => (c.surface, c.muted, c.line),
        Role::Navigation(false) => (Color::TRANSPARENT, c.muted, Color::TRANSPARENT),
    };
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let hovered_background = if matches!(role, Role::Primary) {
        // Darken light-theme fills and lighten dark-theme fills to keep labels readable.
        let tint = if c.on_primary == Color::WHITE {
            Color::BLACK
        } else {
            Color::WHITE
        };
        Color {
            r: background.r * 0.9 + tint.r * 0.1,
            g: background.g * 0.9 + tint.g * 0.1,
            b: background.b * 0.9 + tint.b * 0.1,
            a: 1.,
        }
    } else if matches!(role, Role::Navigation(false)) {
        c.secondary_soft
    } else {
        Color {
            r: background.r * 0.9 + c.accent.r * 0.1,
            g: background.g * 0.9 + c.accent.g * 0.1,
            b: background.b * 0.9 + c.accent.b * 0.1,
            a: 1.,
        }
    };
    let mut style = button::Style {
        background: Some(
            if hovered {
                hovered_background
            } else {
                background
            }
            .into(),
        ),
        text_color: foreground,
        border: border(
            if hovered {
                match role {
                    Role::Primary => hovered_background,
                    Role::Secondary | Role::Choice(false) => c.secondary,
                    Role::Danger => c.danger,
                    Role::Choice(true) | Role::Navigation(_) => c.accent,
                }
            } else {
                outline
            },
            8.,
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
            8.,
        ),
        icon: c.muted,
        placeholder: c.muted,
        value: c.text,
        selection: c.accent_soft,
    }
}

pub(super) fn dropdown(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let c = colors(theme);
    pick_list::Style {
        text_color: c.text,
        placeholder_color: c.muted,
        handle_color: c.muted,
        background: c.surface.into(),
        border: border(
            if matches!(status, pick_list::Status::Active) {
                c.line
            } else {
                c.accent
            },
            8.,
        ),
    }
}

pub(super) fn dropdown_menu(theme: &Theme) -> menu::Style {
    let c = colors(theme);
    menu::Style {
        background: c.surface.into(),
        border: border(c.line, 8.),
        text_color: c.text,
        selected_text_color: c.text,
        selected_background: c.accent_soft.into(),
        ..menu::default(theme)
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

/// Role colors are shared by machine cards, badges and the farm diagram.
pub(super) fn machine_colors(theme: &Theme, role: super::MachineRole) -> (Color, Color, Color) {
    let c = colors(theme);
    match role {
        super::MachineRole::Owner => (c.primary_fill, c.on_primary, c.accent),
        super::MachineRole::Member => (c.secondary_soft, c.text, c.secondary),
        super::MachineRole::Unknown | super::MachineRole::NoFarm => (c.surface, c.muted, c.line),
    }
}

pub(super) fn machine_card(theme: &Theme, role: Option<super::MachineRole>) -> container::Style {
    let Some(role) = role else { return card(theme) };
    let (_, _, outline) = machine_colors(theme, role);
    container::Style {
        background: Some(
            if role == super::MachineRole::Owner {
                colors(theme).accent_soft
            } else {
                colors(theme).surface
            }
            .into(),
        ),
        border: border(outline, 12.),
        ..card(theme)
    }
}

#[cfg(test)]
mod tests;
