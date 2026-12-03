//! Keyboard focus for iced buttons (the toolkit button is pointer-only).
use super::Message;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
    widget::{Id, Operation, Tree, operation::Focusable, tree},
};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme};

pub(super) fn wrap<'a>(
    content: impl Into<Element<'a, Message>>,
    id: String,
    action: Option<Message>,
) -> Element<'a, Message> {
    Element::new(KeyboardButton {
        content: content.into(),
        id: Id::from(id),
        action,
    })
}

struct KeyboardButton<'a> {
    content: Element<'a, Message>,
    id: Id,
    action: Option<Message>,
}

struct State {
    id: Id,
    focused: bool,
}

impl Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }
    fn focus(&mut self) {
        self.focused = true;
    }
    fn unfocus(&mut self) {
        self.focused = false;
    }
}

impl Widget<Message, Theme, Renderer> for KeyboardButton<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State {
            id: self.id.clone(),
            focused: false,
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.content.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        if state.id != self.id || self.action.is_none() {
            state.id = self.id.clone();
            state.focused = false;
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        operation: &mut dyn Operation,
    ) {
        // Do not traverse disabled controls or a modal's background subtree.
        if self.action.is_some() {
            operation.focusable(
                Some(&self.id),
                layout.bounds(),
                tree.state.downcast_mut::<State>(),
            );
        }
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        use iced::keyboard::{Event as KeyEvent, Key, key::Named};
        if self.action.is_none() && matches!(event, Event::Keyboard(_)) {
            return;
        }
        let state = tree.state.downcast_mut::<State>();
        if let Event::Keyboard(KeyEvent::KeyPressed {
            key: Key::Named(Named::Enter | Named::Space),
            modifiers,
            repeat,
            ..
        }) = event
            && state.focused
            && let Some(action) = &self.action
            && !modifiers.command()
            && !modifiers.control()
            && !modifiers.alt()
        {
            if !repeat {
                shell.publish(action.clone());
            }
            shell.capture_event();
            return;
        }
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        ) {
            state.focused = self.action.is_some() && cursor.is_over(layout.bounds());
            shell.request_redraw();
        }
        if matches!(event, Event::Window(iced::window::Event::Unfocused)) {
            state.focused = false;
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        if self.action.is_some() && tree.state.downcast_ref::<State>().focused {
            use iced::advanced::Renderer as _;
            renderer.with_layer(*viewport, |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: layout.bounds(),
                        border: iced::Border {
                            color: super::style::colors(theme).accent,
                            width: 2.,
                            radius: 6.into(),
                        },
                        ..Default::default()
                    },
                    iced::Color::TRANSPARENT,
                )
            });
        }
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
}

#[cfg(test)]
#[path = "keyboard_button/tests.rs"]
mod tests;
