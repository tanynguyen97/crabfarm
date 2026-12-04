use super::*;

#[test]
fn enabled_controls_respond_to_hover_in_both_themes() {
    for theme in [Theme::Light, Theme::Dark] {
        for role in [
            Role::Primary,
            Role::Secondary,
            Role::Danger,
            Role::Choice(true),
            Role::Choice(false),
            Role::Navigation(true),
            Role::Navigation(false),
        ] {
            let active = control(&theme, button::Status::Active, role);
            let hovered = control(&theme, button::Status::Hovered, role);
            assert_ne!(
                active.background, hovered.background,
                "hover must visibly respond"
            );
        }
    }
}

#[test]
fn non_overflowing_scrollbars_are_invisible_in_both_themes() {
    for theme in [Theme::Light, Theme::Dark] {
        let style = scroll(
            &theme,
            scrollable::Status::Active {
                is_horizontal_scrollbar_disabled: true,
                is_vertical_scrollbar_disabled: true,
            },
        );
        for rail in [style.vertical_rail, style.horizontal_rail] {
            assert!(
                rail.background.is_none(),
                "non-overflowing rails must not draw a track"
            );
            assert_eq!(rail.scroller.background, Color::TRANSPARENT.into());
        }
    }
}

fn contrast(a: Color, b: Color) -> f32 {
    fn luminance(c: Color) -> f32 {
        let channel = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
    }
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn text_and_controls_have_readable_contrast_in_both_themes() {
    for theme in [Theme::Light, Theme::Dark] {
        let c = colors(&theme);
        for background in [c.surface, c.background, c.sidebar] {
            assert!(contrast(c.text, background) >= 4.5);
            assert!(contrast(c.muted, background) >= 4.5);
        }
        for role in [
            Role::Primary,
            Role::Secondary,
            Role::Danger,
            Role::Choice(true),
            Role::Navigation(true),
            Role::Choice(false),
        ] {
            for status in [
                button::Status::Active,
                button::Status::Hovered,
                button::Status::Pressed,
            ] {
                let style = control(&theme, status, role);
                let iced::Background::Color(background) = style.background.unwrap() else {
                    panic!()
                };
                assert!(
                    contrast(style.text_color, background) >= 4.5,
                    "control contrast must meet WCAG AA, including hover and press"
                );
            }
        }
    }
}
