use super::*;

#[test]
fn light_palette_uses_orange_primary_neutral_secondary_and_black_text() {
    let c = colors(&Theme::Light);
    assert_eq!(c.text, Color::BLACK);
    let primary = control(&Theme::Light, button::Status::Active, Role::Primary);
    assert_eq!(
        primary.background,
        Some(Color::from_rgb8(255, 155, 66).into())
    );
    assert_eq!(primary.text_color, Color::BLACK);
    let secondary = control(&Theme::Light, button::Status::Active, Role::Secondary);
    assert_eq!(secondary.border.color, Color::from_rgb8(91, 105, 122));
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
