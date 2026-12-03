use super::*;
use iced::advanced::{layout, widget::Tree};

fn fixture() -> Dashboard {
    let (mut state, _, _) = State::for_test();
    state.snapshot = Some(Box::new(backend::Snapshot {
        in_farm: false,
        can_invite: false,
        running: false,
        autostart: Some(false),
        local: None,
        peers: vec![],
        counters: vec![],
        jobs: Some(vec![]),
        settings: Default::default(),
    }));
    Dashboard::with_state(state, window::Id::unique())
}

#[test]
fn all_pages_and_dialogs_layout_with_software_renderer_at_supported_sizes() {
    let mut ui = fixture();
    let renderer = iced::Renderer::new(iced::Font::default(), iced::Pixels(16.));
    for size in [
        iced::Size::new(640., 520.),
        iced::Size::new(1080., 760.),
        iced::Size::new(1440., 900.),
    ] {
        for tab in Tab::ALL {
            ui.state.tab = tab;
            for dialog in [
                None,
                Some(Dialog::Setup),
                Some(Dialog::JoinFarm),
                Some(Dialog::JoinFarmConfirm),
                Some(Dialog::Invite),
                Some(Dialog::RouteEnable(true)),
                Some(Dialog::Confirm(Confirmation::ClearCache)),
            ] {
                ui.state.dialog = dialog;
                ui.rebuild();
                let mut element = ui.view(ui.window);
                let mut tree = Tree::new(element.as_widget());
                let node = element.as_widget_mut().layout(
                    &mut tree,
                    &renderer,
                    &layout::Limits::new(size, size),
                );
                assert_eq!(node.size(), size);
                fn check(node: &layout::Node) {
                    let bounds = node.bounds();
                    assert!(bounds.width.is_finite() && bounds.height.is_finite());
                    assert!(bounds.width >= 0. && bounds.height >= 0.);
                    for child in node.children() {
                        check(child);
                    }
                }
                check(&node);
                if dialog.is_some() {
                    let overlay = node.children().last().unwrap();
                    let modal = overlay.children().first().unwrap();
                    assert!(modal.bounds().height <= size.height - 40.);
                }
            }
        }
    }
}

#[test]
fn metadata_selection_survives_refresh_and_rejects_all_edits() {
    let mut ui = fixture();
    let _ = ui.update(Message::Text(0, text_editor::Action::SelectAll));
    let selected = match &ui.blocks[0] {
        Block::Text { content, .. } => content.selection(),
        _ => panic!(),
    };
    assert!(selected.is_some());
    for edit in [
        text_editor::Edit::Insert('x'),
        text_editor::Edit::Paste(std::sync::Arc::new("replacement".into())),
        text_editor::Edit::Enter,
        text_editor::Edit::Backspace,
        text_editor::Edit::Delete,
        text_editor::Edit::Indent,
        text_editor::Edit::Unindent,
    ] {
        let _ = ui.update(Message::Text(0, text_editor::Action::Edit(edit)));
    }
    ui.rebuild();
    match &ui.blocks[0] {
        Block::Text { content, .. } => assert_eq!(content.selection(), selected),
        _ => panic!(),
    }
}

#[test]
fn styled_pages_render_in_light_and_dark_without_a_window() {
    use iced::advanced::{Layout, renderer::Headless};
    let mut ui = fixture();
    let size = iced::Size::new(1080., 760.);
    for theme in [Theme::Light, Theme::Dark] {
        for tab in Tab::ALL {
            ui.state.tab = tab;
            ui.rebuild();
            let mut renderer = iced::Renderer::new(iced::Font::default(), iced::Pixels(14.));
            let mut element = ui.view(ui.window);
            let mut tree = Tree::new(element.as_widget());
            let node = element.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(size, size),
            );
            element.as_widget_mut().update(
                &mut tree,
                &iced::Event::Window(window::Event::RedrawRequested(iced::time::Instant::now())),
                Layout::new(&node),
                iced::mouse::Cursor::Unavailable,
                &renderer,
                &mut iced::advanced::clipboard::Null,
                &mut iced::advanced::Shell::new(&mut Vec::new()),
                &iced::Rectangle::with_size(size),
            );
            element.as_widget().draw(
                &tree,
                &mut renderer,
                &theme,
                &iced::advanced::renderer::Style {
                    text_color: style::colors(&theme).text,
                },
                Layout::new(&node),
                iced::mouse::Cursor::Unavailable,
                &iced::Rectangle::with_size(size),
            );
            let pixels = renderer.screenshot(
                iced::Size::new(1080, 760),
                1.,
                style::colors(&theme).background,
            );
            assert_eq!(pixels.len(), 1080 * 760 * 4);
            assert!(
                pixels.chunks_exact(4).any(|p| p != &pixels[..4]),
                "page must not be a blank surface"
            );
            // Optional review output contains synthetic fixtures only, never farm data.
            if let Some(directory) = std::env::var_os("CRABFARM_UI_PREVIEW_DIR") {
                let path = std::path::PathBuf::from(directory).join(format!(
                    "{}-{}.rgba",
                    tab.title().replace(' ', "-"),
                    if theme == Theme::Dark {
                        "dark"
                    } else {
                        "light"
                    }
                ));
                std::fs::write(path, pixels).expect("write requested software-rendered preview");
            }
        }
    }
}

#[test]
fn real_pointer_events_navigate_and_modal_blocks_the_same_background_control() {
    use iced::advanced::{Layout, Shell};
    use iced::{Event, Point, Rectangle, mouse};
    let mut ui = fixture();
    let renderer = iced::Renderer::new(iced::Font::default(), iced::Pixels(16.));
    let size = iced::Size::new(640., 520.);
    let viewport = Rectangle::with_size(size);
    let click = |ui: &Dashboard, point: Point| {
        let mut element = ui.view(ui.window);
        let mut tree = Tree::new(element.as_widget());
        let node =
            element
                .as_widget_mut()
                .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
        let mut messages = Vec::new();
        for event in [
            Event::Mouse(mouse::Event::CursorMoved { position: point }),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ] {
            element.as_widget_mut().update(
                &mut tree,
                &event,
                Layout::new(&node),
                mouse::Cursor::Available(point),
                &renderer,
                &mut iced::advanced::clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
        }
        messages
    };
    let point = (40..300)
        .step_by(4)
        .find_map(|y| {
            let point = Point::new(90., y as f32);
            click(&ui, point)
                .iter()
                .any(|m| matches!(m, Message::Act(Action::Tab(Tab::Machines))))
                .then_some(point)
        })
        .expect("Machines navigation must be reachable without scrolling");
    for message in click(&ui, point) {
        let _ = ui.update(message);
    }
    assert!(matches!(ui.state.tab, Tab::Machines));
    let _ = ui.update(Message::Act(Action::Setup));
    assert!(
        click(&ui, point)
            .iter()
            .all(|m| !matches!(m, Message::Act(Action::Tab(_))))
    );
}
