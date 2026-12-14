use super::*;

#[test]
fn enabled_controls_respond_to_hover_in_both_themes() {
    for theme in AccentChoice::ALL
        .into_iter()
        .flat_map(|choice| [theme(choice, false), theme(choice, true)])
    {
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
    for theme in AccentChoice::ALL
        .into_iter()
        .flat_map(|choice| [theme(choice, false), theme(choice, true)])
    {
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
    for theme in AccentChoice::ALL
        .into_iter()
        .flat_map(|choice| [theme(choice, false), theme(choice, true)])
    {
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
                    "{theme} {role:?} {status:?} contrast must meet WCAG AA, including hover and press"
                );
            }
        }
    }
}

#[test]
fn default_palette_keeps_orange_as_the_main_color() {
    for (theme, expected) in [
        (Theme::Light, Color::from_rgb8(180, 60, 10)),
        (Theme::Dark, Color::from_rgb8(253, 186, 116)),
    ] {
        let c = colors(&theme);
        assert_eq!(c.accent, expected);
        assert_eq!(c.primary_fill, expected);
    }
}

#[test]
fn arrival_highlight_is_fixed_calm_blue_independent_of_accent() {
    for dark in [false, true] {
        let expected = if dark {
            Color::from_rgb8(96, 165, 250)
        } else {
            Color::from_rgb8(37, 99, 235)
        };
        for choice in AccentChoice::ALL {
            let c = colors(&theme(choice, dark));
            assert_eq!(
                c.arrival, expected,
                "a newly appeared row must keep the same calm blue for the {choice:?} accent"
            );
            assert_ne!(c.arrival, c.danger, "arrival must not read as a failure");
            assert_ne!(c.arrival, c.success, "arrival must differ from success");
        }
        let red = colors(&theme(AccentChoice::Red, dark));
        assert_ne!(
            red.arrival, red.accent,
            "the Red accent must not turn appearing rows red"
        );
    }
}

#[test]
fn selected_color_reaches_controls_and_keeps_neutral_surfaces() {
    for dark in [false, true] {
        let baseline = colors(&theme(AccentChoice::Orange, dark));
        for choice in AccentChoice::ALL {
            let selected = theme(choice, dark);
            let c = colors(&selected);
            assert_eq!(c.accent, selected.palette().primary);
            assert_eq!(c.primary_fill, selected.palette().primary);
            assert_eq!(c.surface, baseline.surface);
            assert_eq!(c.text, baseline.text);
            assert_eq!(
                metadata(&selected, text_editor::Status::Active).selection,
                c.accent_soft
            );
            assert_eq!(
                input(&selected, text_input::Status::Focused { is_hovered: false })
                    .border
                    .color,
                c.accent
            );
        }
    }
}
