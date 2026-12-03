use super::*;
use crate::{dashboard::Action, model::Tab};
use iced::keyboard;

#[test]
fn focused_button_activates_with_enter_and_space_only_when_enabled() {
    let renderer = iced::Renderer::new(iced::Font::default(), iced::Pixels(14.));
    for enabled in [true, false] {
        for focused in [true, false] {
            for repeat in [true, false] {
                for modifiers in [
                    keyboard::Modifiers::empty(),
                    keyboard::Modifiers::CTRL,
                    keyboard::Modifiers::ALT,
                ] {
                    for key in [keyboard::key::Named::Enter, keyboard::key::Named::Space] {
                        let action = enabled.then_some(Message::Act(Action::Tab(Tab::Machines)));
                        let mut button = wrap(
                            iced::widget::button("Machines"),
                            "test-button".into(),
                            action,
                        );
                        let mut tree = Tree::new(button.as_widget());
                        let size = iced::Size::new(200., 60.);
                        let node = button.as_widget_mut().layout(
                            &mut tree,
                            &renderer,
                            &layout::Limits::new(iced::Size::ZERO, size),
                        );
                        if focused {
                            button.as_widget_mut().operate(
                                &mut tree,
                                Layout::new(&node),
                                &renderer,
                                &mut iced::advanced::widget::operation::focusable::focus::<()>(
                                    Id::new("test-button"),
                                ),
                            );
                        }
                        let event = Event::Keyboard(keyboard::Event::KeyPressed {
                            key: keyboard::Key::Named(key),
                            modified_key: keyboard::Key::Named(key),
                            physical_key: keyboard::key::Physical::Unidentified(
                                keyboard::key::NativeCode::Unidentified,
                            ),
                            location: keyboard::Location::Standard,
                            modifiers,
                            text: None,
                            repeat,
                        });
                        let mut messages = vec![];
                        button.as_widget_mut().update(
                            &mut tree,
                            &event,
                            Layout::new(&node),
                            mouse::Cursor::Unavailable,
                            &renderer,
                            &mut iced::advanced::clipboard::Null,
                            &mut Shell::new(&mut messages),
                            &Rectangle::with_size(size),
                        );
                        assert_eq!(
                            messages.len(),
                            usize::from(enabled && focused && !repeat && modifiers.is_empty())
                        );
                        if let Some(message) = messages.first() {
                            assert!(matches!(message, Message::Act(Action::Tab(Tab::Machines))));
                        }
                    }
                }
            }
        }
    }
}
