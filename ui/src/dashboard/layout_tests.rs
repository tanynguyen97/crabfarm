use super::*;
use iced::advanced::{layout, widget::Tree};

fn styled_renderer() -> iced::Renderer {
    static LOAD_FONTS: std::sync::Once = std::sync::Once::new();
    LOAD_FONTS.call_once(|| {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .unwrap();
        for font in style::FONTS {
            fonts.load_font(std::borrow::Cow::Borrowed(font));
        }
    });
    iced::Renderer::new(style::BODY, iced::Pixels(style::BODY_SIZE))
}

fn fixture() -> Dashboard {
    let (mut state, _, _) = State::for_test();
    state.snapshot = Some(Box::new(backend::Snapshot {
        repositories: vec![],
        in_farm: false,
        can_invite: false,
        invite_addresses: vec![],
        running: false,
        autostart: Ok(false),
        local: None,
        peers: vec![],
        counters: vec![],
        jobs: Some(Default::default()),
        settings: Default::default(),
        cache_path: std::path::absolute("fixture-cache").unwrap(),
    }));
    Dashboard::with_state(state, window::Id::unique())
}

fn is_job_row(node: &layout::Node) -> bool {
    node.children().len() == 7
        && node.children().iter().enumerate().all(|(index, cell)| {
            if index == 1 {
                cell.size().height >= 32.
            } else {
                cell.size().height == 32.
            }
        })
}

fn find_job_row(
    node: &layout::Node,
    offset: iced::Vector,
) -> Option<(&layout::Node, iced::Vector)> {
    let bounds = node.bounds();
    let origin = offset + iced::Vector::new(bounds.x, bounds.y);
    if is_job_row(node) {
        return Some((node, origin));
    }
    node.children()
        .iter()
        .find_map(|child| find_job_row(child, origin))
}

fn page_destinations() -> impl Iterator<Item = (Tab, SettingsSection)> {
    Tab::ALL.into_iter().flat_map(|tab| {
        SettingsSection::ALL
            .into_iter()
            .filter(move |section| tab == Tab::Settings || *section == SettingsSection::Appearance)
            .map(move |section| (tab, section))
    })
}

#[test]
fn every_page_title_has_an_icon_beside_selectable_text() {
    let mut ui = fixture();
    let renderer = styled_renderer();
    for tab in Tab::ALL {
        ui.state.tab = tab;
        ui.rebuild();
        let mut element = ui.render_blocks(&ui.blocks, false);
        let mut tree = Tree::new(element.as_widget());
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(iced::Size::ZERO, iced::Size::new(392., 1000.)),
        );
        let title = &node.children()[0];
        assert_eq!(
            title.children().len(),
            2,
            "page title must contain an icon and text"
        );
        assert_eq!(title.children()[0].size(), iced::Size::new(24., 24.));
        assert!(title.children()[1].size().width > 0.);
        if tab == Tab::Settings {
            let subtabs = &node.children()[1];
            assert!(subtabs.size().width <= 392.);
            assert!(
                subtabs.size().height > 40.,
                "subtabs must follow the title directly and wrap at compact widths"
            );
        }
    }
}

#[test]
fn settings_subtabs_stay_put_across_scrolling_and_section_changes() {
    use iced::advanced::{
        Layout, Shell,
        widget::{Id, Operation, operation::Focusable},
    };
    use iced::{Event, Point, Rectangle, mouse};

    #[derive(Default)]
    struct Navigation {
        offset: iced::Vector,
        pending_offset: iced::Vector,
        bounds: Vec<Rectangle>,
        scroll_offsets: Vec<iced::Vector>,
    }
    impl Operation for Navigation {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            let offset = self.offset;
            self.offset += std::mem::take(&mut self.pending_offset);
            visit(self);
            self.offset = offset;
        }
        fn scrollable(
            &mut self,
            _: Option<&Id>,
            _: Rectangle,
            _: Rectangle,
            translation: iced::Vector,
            _: &mut dyn iced::advanced::widget::operation::Scrollable,
        ) {
            self.pending_offset = translation;
            self.scroll_offsets.push(translation);
        }
        fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
            if SettingsSection::ALL
                .into_iter()
                .any(|section| id == Some(&Id::from(format!("settings-nav-{}", section.label()))))
            {
                self.bounds.push(bounds - self.offset);
            }
        }
    }

    let mut ui = fixture();
    let renderer = styled_renderer();
    ui.state.tab = Tab::Settings;
    let mut scrolled = false;
    for size in [
        iced::Size::new(640., 520.),
        iced::Size::new(1080., 760.),
        iced::Size::new(1440., 900.),
    ] {
        ui.rebuild();
        let mut tree = Tree::new(ui.view(ui.window).as_widget());
        let mut baseline = None;
        for section in SettingsSection::ALL.into_iter().cycle().take(10) {
            let _ = ui.update(Message::Act(Action::SettingsSection(section)));
            let mut element = ui.view(ui.window);
            tree.diff(element.as_widget());
            let node = element.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(size, size),
            );
            for scroll in [false, true] {
                if scroll {
                    element.as_widget_mut().update(
                        &mut tree,
                        &Event::Mouse(mouse::Event::WheelScrolled {
                            delta: mouse::ScrollDelta::Pixels { x: 0., y: -60. },
                        }),
                        Layout::new(&node),
                        mouse::Cursor::Available(Point::new(size.width - 60., size.height - 80.)),
                        &renderer,
                        &mut iced::advanced::clipboard::Null,
                        &mut Shell::new(&mut Vec::new()),
                        &Rectangle::with_size(size),
                    );
                }
                let mut navigation = Navigation::default();
                element.as_widget_mut().operate(
                    &mut tree,
                    Layout::new(&node),
                    &renderer,
                    &mut navigation,
                );
                assert_eq!(navigation.bounds.len(), SettingsSection::ALL.len());
                if scroll {
                    scrolled |= navigation.scroll_offsets.iter().any(|offset| offset.y > 0.);
                }
                if let Some(expected) = &baseline {
                    assert_eq!(
                        &navigation.bounds,
                        expected,
                        "Settings subtabs must stay put for {} at {size:?} (scroll={scroll})",
                        section.label(),
                    );
                } else {
                    baseline = Some(navigation.bounds);
                }
            }
        }
    }
    assert!(
        scrolled,
        "overflowing section content must remain scrollable"
    );
}

#[test]
fn keyboard_navigation_registers_buttons_and_excludes_the_modal_background() {
    use iced::advanced::{
        Layout,
        widget::{Id, Operation, operation::Focusable},
    };
    #[derive(Default)]
    struct Stops(Vec<Option<Id>>);
    impl Operation for Stops {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: iced::Rectangle, _: &mut dyn Focusable) {
            self.0.push(id.cloned());
        }
    }
    let mut ui = fixture();
    let renderer = styled_renderer();
    ui.state.tab = Tab::Settings;
    for modal in [false, true] {
        ui.state.dialog = modal.then_some(Dialog::NodeControl);
        ui.rebuild();
        let mut element = ui.view(ui.window);
        let mut tree = Tree::new(element.as_widget());
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(iced::Size::ZERO, iced::Size::new(1080., 760.)),
        );
        let mut stops = Stops::default();
        element
            .as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut stops);
        for tab in Tab::ALL {
            assert_eq!(
                stops
                    .0
                    .contains(&Some(Id::from(format!("nav-{}", tab.title())))),
                !modal
            );
        }
        for section in SettingsSection::ALL {
            assert_eq!(
                stops
                    .0
                    .contains(&Some(Id::from(format!("settings-nav-{}", section.label())))),
                !modal
            );
        }
        if modal {
            assert!(stops.0.contains(&Some(Id::new("close-dialog"))));
            // The page's selectable metadata editors must be excluded too.
            let mut dialog = ui.render_blocks(&ui.dialog_blocks, true);
            let mut dialog_tree = Tree::new(dialog.as_widget());
            let dialog_node = dialog.as_widget_mut().layout(
                &mut dialog_tree,
                &renderer,
                &layout::Limits::new(iced::Size::ZERO, iced::Size::new(432., 200.)),
            );
            let mut dialog_stops = Stops::default();
            dialog.as_widget_mut().operate(
                &mut dialog_tree,
                Layout::new(&dialog_node),
                &renderer,
                &mut dialog_stops,
            );
            assert_eq!(stops.0.len(), dialog_stops.0.len() + 3);
        }
    }
}

#[test]
fn node_control_modal_keeps_stop_restart_and_cancel_keyboard_accessible() {
    use iced::advanced::{
        Layout,
        widget::{Id, Operation, operation::Focusable},
    };
    #[derive(Default)]
    struct Controls(Vec<Id>);
    impl Operation for Controls {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: iced::Rectangle, _: &mut dyn Focusable) {
            if let Some(id) = id {
                self.0.push(id.clone());
            }
        }
    }
    let mut ui = fixture();
    ui.state.snapshot.as_mut().unwrap().in_farm = true;
    ui.state.snapshot.as_mut().unwrap().running = true;
    ui.state.dialog = Some(Dialog::NodeControl);
    let renderer = styled_renderer();
    for busy in [false, true] {
        ui.state.busy = busy;
        ui.rebuild();
        let mut element = ui.view(ui.window);
        let mut tree = Tree::new(element.as_widget());
        let size = iced::Size::new(640., 520.);
        let node =
            element
                .as_widget_mut()
                .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
        let mut controls = Controls::default();
        element
            .as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut controls);
        for id in ["submit-Stop", "submit-Restart"] {
            assert_eq!(
                controls.0.contains(&Id::new(id)),
                !busy,
                "node choices must be keyboard accessible only when idle"
            );
        }
        assert!(controls.0.contains(&Id::new("close-dialog")));
        assert!(!controls.0.contains(&Id::new("submit-Confirm")));
        for tab in Tab::ALL {
            assert!(
                !controls
                    .0
                    .contains(&Id::from(format!("nav-{}", tab.title())))
            );
        }
    }
}

#[test]
fn activity_rows_fit_the_card_without_a_horizontal_scroller() {
    let ui = fixture();
    let mut blocks = vec![];
    dialogs::heading(&mut blocks, "Activity");
    for i in 0..3 {
        blocks.push(Block::JobRow {
            id: (i > 0).then_some(crabfarm::proto::JobId([i; 16])),
            started_at: (i > 0).then(|| "2026-12-05 12:34:56 UTC+07:00".into()),
            cells: [
                "repo",
                "crate",
                "Local",
                "Succeeded",
                "1h23m ago",
                "1s",
                "—",
            ]
            .map(text_editor::Content::with_text),
        });
    }
    let renderer = styled_renderer();
    for width in [392., 1080.] {
        let mut element = ui.render_blocks(&blocks, false);
        let mut tree = Tree::new(element.as_widget());
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(iced::Size::ZERO, iced::Size::new(width, 1000.)),
        );
        let card = node.children().last().unwrap();
        let section = &card.children()[0];
        let mut rows = 0;
        fn assert_rows_fit(node: &layout::Node, available: f32, rows: &mut usize) {
            if is_job_row(node) {
                *rows += 1;
                assert!(
                    node.size().width <= available + 0.01,
                    "row width {} must not exceed the {available}-wide card",
                    node.size().width
                );
            }
            for child in node.children() {
                assert_rows_fit(child, available, rows);
            }
        }
        assert_rows_fit(section, section.size().width, &mut rows);
        assert_eq!(
            rows, 3,
            "every activity row must be laid out at width {width}"
        );
    }
}

#[test]
fn activity_crate_names_wrap_and_grow_only_the_crate_cell() {
    let ui = fixture();
    let renderer = styled_renderer();
    for (name, wraps) in [
        ("syn", false),
        (
            "long_crate_name_without_spaces_for_testing_wrapping_in_activity_rows",
            true,
        ),
        (
            "longcratenamewithoutanywordbreaksfortestingwrappinginactivityrows",
            true,
        ),
    ] {
        let mut blocks = vec![];
        dialogs::heading(&mut blocks, "Activity");
        blocks.push(Block::JobRow {
            id: Some(crabfarm::proto::JobId([1; 16])),
            started_at: None,
            cells: ["repo", name, "Local", "Succeeded", "1h23m ago", "1s", "—"]
                .map(text_editor::Content::with_text),
        });
        for width in [392., 1080.] {
            let mut element = ui.render_blocks(&blocks, false);
            let mut tree = Tree::new(element.as_widget());
            let node = element.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(iced::Size::ZERO, iced::Size::new(width, 2000.)),
            );
            let card = node.children().last().unwrap();
            let section = &card.children()[0];
            let table = section.children().last().unwrap();
            let row_container = &table.children()[0];
            let row = &row_container.children()[0];
            assert_eq!(row.children().len(), 7);
            let crate_cell = &row.children()[1];
            if wraps {
                assert!(
                    crate_cell.size().height > 32.,
                    "{name} must wrap at width {width}"
                );
            } else {
                assert_eq!(crate_cell.size().height, 32., "short names stay compact");
            }
            assert_eq!(row.size().height, crate_cell.size().height);
            assert_eq!(row_container.size().height, row.size().height);
            assert!(row.size().width <= section.size().width + 0.01);
            for (index, cell) in row.children().iter().enumerate() {
                assert_eq!(cell.bounds().y, 0., "cells stay top-aligned");
                assert!(cell.bounds().x + cell.size().width <= row.size().width + 0.01);
                if index != 1 {
                    assert_eq!(cell.size().height, 32., "other columns stay compact");
                }
            }
        }
    }
}

#[test]
fn longest_local_reason_fits_its_column() {
    use iced::advanced::text::{LineHeight, Paragraph as _, Shaping, Text, Wrapping};

    let mut ui = fixture();
    ui.state.tab = Tab::Activity;
    let mut snapshot = crate::dashboard::tests::snapshot();
    snapshot.local = Some(crabfarm::proto::Status {
        node_id: crabfarm::proto::NodeId([1; 16]),
        node_name: "fixture".into(),
        host_triple: "fixture".into(),
        slots_total: 1,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    });
    snapshot.jobs = Some(
        vec![crabfarm::proto::JobActivity {
            job_id: crabfarm::proto::JobId([7; 16]),
            crate_name: "fixture".into(),
            started_unix_ms: 1,
            elapsed_ms: 1,
            destination: Some(crabfarm::proto::JobDestination::Local),
            state: crabfarm::proto::JobState::Succeeded,
            local_reason: Some(crabfarm::proto::LocalReason::UnsupportedInvocation),
            repo_name: None,
        }]
        .into(),
    );
    ui.state.snapshot = Some(Box::new(snapshot));
    ui.rebuild();
    let renderer = styled_renderer();
    let mut element = ui.view(ui.window);
    let mut tree = Tree::new(element.as_widget());
    let size = iced::Size::new(1080., 760.);
    let node =
        element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
    let (row, _) = find_job_row(&node, iced::Vector::ZERO).expect("job row");
    // The desktop text editor draws its value with 5 pixels of padding on each side.
    let available = row.children()[6].size().width - 10.;
    let reason =
        crabfarm::local_guidance::for_reason(crabfarm::proto::LocalReason::UnsupportedInvocation);
    let reason = format!("UnsupportedInvocation · {}", reason.kind.label());
    type RenderParagraph = <iced::Renderer as iced::advanced::text::Renderer>::Paragraph;
    let paragraph = <RenderParagraph as iced::advanced::text::Paragraph>::with_text(Text {
        content: &reason,
        bounds: iced::Size::new(f32::INFINITY, f32::INFINITY),
        size: iced::Pixels(view::ACTIVITY_REASON_SIZE),
        line_height: LineHeight::default(),
        font: style::BODY,
        align_x: iced::advanced::text::Alignment::Default,
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::default(),
        wrapping: Wrapping::default(),
    });
    assert!(
        paragraph.min_width() <= available,
        "longest local reason needs {} pixels but its cell only has {available}",
        paragraph.min_width()
    );
}

#[test]
fn dispatcher_controls_have_a_visible_card_without_disclosure_controls() {
    let mut ui = fixture();
    ui.state.tab = Tab::Settings;
    ui.state.machine_checks.checked = true;
    ui.settings_section = SettingsSection::MachineSetup;
    let renderer = styled_renderer();
    for details in [false, true] {
        ui.diagnostic_details = details;
        for busy in [false, true] {
            ui.state.busy = busy;
            ui.rebuild();
            let start = ui
                .blocks
                .iter()
                .position(|block| {
                    matches!(block,
                        Block::Text { content, .. } if content.text() == "Cargo dispatcher"
                    )
                })
                .unwrap();
            let end = ui
                .blocks
                .iter()
                .position(|block| {
                    matches!(block,
                        Block::Text { content, .. } if content.text() == "Diagnostics"
                    )
                })
                .unwrap();
            let mut element = ui.render_blocks_at(&ui.blocks[start..end], false, start);
            let mut tree = Tree::new(element.as_widget());
            let node = element.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(iced::Size::ZERO, iced::Size::new(392., 2000.)),
            );
            assert_eq!(node.children().len(), 1, "dispatcher has its own card");
            let card = &node.children()[0];
            let section = &card.children()[0];
            assert_eq!(
                section.children().len(),
                4,
                "dispatcher heading, explanation, actions and PATH guidance must always be visible"
            );
        }
    }
}

#[test]
fn all_pages_and_dialogs_layout_with_software_renderer_at_supported_sizes() {
    let mut ui = fixture();
    let snapshot = ui.state.snapshot.as_mut().unwrap();
    snapshot.in_farm = true;
    snapshot.can_invite = true;
    snapshot.invite_addresses = vec!["192.168.1.25:49123".into(), "100.64.0.8:49123".into()];
    let renderer = styled_renderer();
    for size in [
        iced::Size::new(640., 520.),
        iced::Size::new(1080., 760.),
        iced::Size::new(1440., 900.),
    ] {
        for (tab, section) in page_destinations() {
            ui.state.tab = tab;
            ui.settings_section = section;
            for dialog in [
                None,
                Some(Dialog::Setup),
                Some(Dialog::JoinFarm),
                Some(Dialog::JoinFarmConfirm),
                Some(Dialog::Invite),
                Some(Dialog::NodeControl),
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
fn action_groups_keep_full_labels_inside_compact_cards() {
    let ui = fixture();
    let renderer = styled_renderer();
    use crabfarm::config::BuildMode;
    let groups = [
        vec![
            ("Automatic", Action::BuildMode(BuildMode::Automatic), true),
            (
                "Prefer remote",
                Action::BuildMode(BuildMode::PreferRemote),
                true,
            ),
            (
                "Prefer local",
                Action::BuildMode(BuildMode::PreferLocal),
                true,
            ),
            ("Adaptive", Action::BuildMode(BuildMode::Adaptive), true),
        ],
        vec![
            ("Choose folder…", Action::Browse, true),
            ("Enable routing…", Action::RouteEnable(true), true),
            ("Disable…", Action::RouteEnable(false), true),
        ],
        StatusFilter::ALL
            .into_iter()
            .map(|f| (f.label(), Action::Status(f), true))
            .collect(),
    ];
    for actions in groups {
        let blocks = [Block::Buttons(actions)];
        let mut element = ui.render_blocks(&blocks, false);
        let mut tree = Tree::new(element.as_widget());
        // Exercise a constrained card rather than relying on the full page width.
        let width = 280.;
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(iced::Size::ZERO, iced::Size::new(width, 1000.)),
        );
        let group = &node.children()[0];
        for control in group.children() {
            let bounds = control.bounds();
            assert!(
                bounds.x + bounds.width <= width + 0.01,
                "action overflows the compact card: {bounds:?}"
            );
            let label = &control.children()[0];
            assert!(
                label.size().width <= bounds.width - 24. + 0.01,
                "action label must fit without clipping"
            );
        }
        let natural_width: f32 = group
            .children()
            .iter()
            .map(|control| control.size().width)
            .sum::<f32>()
            + 6. * group.children().len().saturating_sub(1) as f32;
        if natural_width > width {
            assert!(
                group
                    .children()
                    .iter()
                    .any(|control| control.bounds().y > 0.),
                "long action groups should wrap onto another line"
            );
            for pair in group.children().windows(2) {
                let previous = pair[0].bounds();
                let next = pair[1].bounds();
                if next.y > previous.y {
                    assert!(
                        next.y - (previous.y + previous.height) >= 8.,
                        "wrapped actions need breathing room between rows"
                    );
                }
            }
        }
    }
}

#[test]
fn populated_activity_rows_draw_without_reborrowing_editor_content() {
    use iced::advanced::Layout;
    let ui = fixture();
    let mut blocks = vec![];
    dialogs::heading(&mut blocks, "Activity");
    blocks.push(Block::JobRow {
        id: None,
        started_at: None,
        cells: [
            "Repo",
            "Crate",
            "Destination",
            "Status",
            "Start time",
            "Elapsed",
            "Reason",
        ]
        .map(text_editor::Content::with_text),
    });
    for (i, status) in ["Succeeded", "Failed", "Disconnected", "Running"]
        .into_iter()
        .enumerate()
    {
        blocks.push(Block::JobRow {
            id: Some(crabfarm::proto::JobId([i as u8; 16])),
            started_at: Some("2026-12-05 12:34:56 UTC+07:00".into()),
            cells: ["repo", "fixture", "Local", status, "1h23m ago", "1s", "—"]
                .map(text_editor::Content::with_text),
        });
    }
    for theme in [Theme::Light, Theme::Dark] {
        let mut renderer = styled_renderer();
        let mut element = ui.render_blocks(&blocks, false);
        let mut tree = Tree::new(element.as_widget());
        let size = iced::Size::new(1080., 760.);
        let node =
            element
                .as_widget_mut()
                .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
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
    }
}

#[test]
fn styled_pages_render_in_light_and_dark_without_a_window() {
    use iced::advanced::{Layout, renderer::Headless};
    let mut ui = fixture();
    for (accent, dark) in AccentChoice::ALL
        .into_iter()
        .flat_map(|accent| [(accent, false), (accent, true)])
    {
        ui.state.accent = accent;
        ui.state.theme = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        let theme = ui.theme(ui.window).unwrap();
        let include = |(tab, _): &(Tab, SettingsSection)| {
            accent == AccentChoice::Orange || *tab == Tab::Settings
        };
        let pages = page_destinations()
            .filter(include)
            .map(|(tab, section)| (tab, section, None, 1080, 760));
        let compact = page_destinations()
            .filter(include)
            .map(|(tab, section)| (tab, section, None, 640, 520));
        let dialogs = [
            (Dialog::Setup, SettingsSection::MachineSetup),
            (Dialog::JoinFarm, SettingsSection::MachineSetup),
            (Dialog::JoinFarmConfirm, SettingsSection::MachineSetup),
            (Dialog::RouteEnable(true), SettingsSection::MachineSetup),
            (Dialog::RouteEnable(false), SettingsSection::MachineSetup),
            (
                Dialog::Confirm(Confirmation::RouteInstall(true)),
                SettingsSection::MachineSetup,
            ),
            (
                Dialog::Confirm(Confirmation::RouteInstall(false)),
                SettingsSection::MachineSetup,
            ),
            (Dialog::ChangeCache, SettingsSection::Cache),
            (Dialog::ChangeCacheConfirm, SettingsSection::Cache),
            (
                Dialog::Confirm(Confirmation::ClearCache),
                SettingsSection::Cache,
            ),
            (
                Dialog::Confirm(Confirmation::Startup(false)),
                SettingsSection::Startup,
            ),
            (
                Dialog::Confirm(Confirmation::Startup(true)),
                SettingsSection::Startup,
            ),
            (Dialog::Invite, SettingsSection::Builds),
            (Dialog::NodeControl, SettingsSection::Builds),
        ]
        .into_iter()
        // Modal surfaces and background brightness are accent-independent. Keep the
        // complete dialog matrix on the default accent; Settings above covers all four.
        .filter(|_| accent == AccentChoice::Orange)
        .flat_map(|(dialog, section)| {
            [(1080, 760), (640, 520)]
                .map(move |(width, height)| (Tab::Settings, section, Some(dialog), width, height))
        });
        // A tall Machines fixture also exposes the remote diagnostic controls for review.
        let machines_detail = (accent == AccentChoice::Orange).then_some((
            Tab::Machines,
            SettingsSection::Appearance,
            None,
            1080,
            1600,
        ));
        for (tab, section, dialog, width, height) in pages
            .chain(compact)
            .chain(dialogs)
            .chain(machines_detail)
            .chain((accent == AccentChoice::Orange).then_some((
                Tab::Activity,
                SettingsSection::Appearance,
                None,
                1080,
                1400,
            )))
        {
            let size = iced::Size::new(width as f32, height as f32);
            ui.state.tab = tab;
            ui.settings_section = section;
            ui.state.dialog = dialog;
            let saved_snapshot = if matches!(dialog, Some(Dialog::Invite)) {
                let mut snapshot = crate::dashboard::tests::snapshot();
                snapshot.in_farm = true;
                snapshot.can_invite = true;
                snapshot.running = true;
                snapshot.invite_addresses =
                    vec!["192.168.1.25:49123".into(), "100.64.0.8:49123".into()];
                ui.address = snapshot.invite_addresses[0].clone();
                Some(ui.state.snapshot.replace(Box::new(snapshot)))
            } else if tab == Tab::Machines {
                let mut snapshot = crate::dashboard::tests::snapshot();
                snapshot.in_farm = true;
                snapshot.can_invite = false;
                snapshot.running = true;
                let local = crabfarm::proto::Status {
                    node_id: crabfarm::proto::NodeId([1; 16]),
                    node_name: "Garden PC".into(),
                    host_triple: "x86_64-pc-windows-msvc".into(),
                    slots_total: 4,
                    slots_busy: 1,
                    queue_len: 0,
                    speed: 100,
                    toolchains: vec![crabfarm::proto::ToolchainId {
                        release: "1.100.0".into(),
                        commit_hash: "a".repeat(40),
                        commit_date: "2026-11-09".into(),
                        host: "x86_64-pc-windows-msvc".into(),
                    }],
                    targets: vec![vec!["x86_64-pc-windows-msvc".into()]],
                    accepting: true,
                };
                let mut remote = local.clone();
                remote.node_id = crabfarm::proto::NodeId([2; 16]);
                remote.node_name = "Farm desktop".into();
                snapshot.counters = vec![
                    ("farm_host".into(), 0),
                    (format!("farm_host.{}", remote.node_id.to_hex()), 1),
                    ("local_slots".into(), 2),
                ];
                snapshot.peers.push((
                    crabfarm::proto::PeerInfo {
                        node_id: remote.node_id,
                        node_name: remote.node_name.clone(),
                        addrs: vec!["desktop.tailnet:47070".into()],
                        last_seen: 0,
                    },
                    Some(remote),
                ));
                snapshot.local = Some(local);
                Some(ui.state.snapshot.replace(Box::new(snapshot)))
            } else if tab == Tab::Activity {
                let mut snapshot = crate::dashboard::tests::snapshot();
                snapshot.local = Some(crabfarm::proto::Status {
                    node_id: crabfarm::proto::NodeId([1; 16]),
                    node_name: "Chart fixture".into(),
                    host_triple: "x86_64-pc-windows-msvc".into(),
                    slots_total: 4,
                    slots_busy: 0,
                    queue_len: 0,
                    speed: 100,
                    toolchains: vec![],
                    targets: vec![],
                    accepting: true,
                });
                snapshot.counters = vec![
                    ("compile_remote_source.small.samples".into(), 4),
                    ("compile_remote_source.small.ms".into(), 5_000),
                    ("compile_remote_source.small.bytes".into(), 40_960),
                    ("compile_local_source.16mib.samples".into(), 2),
                    ("compile_local_source.16mib.ms".into(), 80_000),
                    ("compile_local_source.16mib.bytes".into(), 72 << 20),
                    ("compile_serving_source.256mib.samples".into(), 1),
                    ("compile_serving_source.256mib.ms".into(), 220_000),
                    ("compile_serving_source.256mib.bytes".into(), 400 << 20),
                ];
                Some(ui.state.snapshot.replace(Box::new(snapshot)))
            } else {
                None
            };
            ui.rebuild();
            let mut renderer = styled_renderer();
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
                iced::Size::new(width, height),
                1.,
                style::colors(&theme).background,
            );
            assert_eq!(pixels.len(), (width * height * 4) as usize);
            assert!(
                pixels.as_chunks::<4>().0.iter().any(|p| p != &pixels[..4]),
                "page must not be a blank surface"
            );
            // The sidebar crab must use the same main color as controls, including when
            // settings changes the accent or the light/dark palette without restarting.
            let accent_color = style::colors(&theme).accent.into_rgba8();
            if dialog.is_none() {
                assert!(
                    (22..56).any(|y| (18..52).any(|x| {
                        let offset = (y * width as usize + x) * 4;
                        pixels[offset..offset + 4] == accent_color
                    })),
                    "header crab must contain the selected main color ({theme})"
                );
            }
            if dialog.is_some() {
                // Blank margins are outside the centered dialog. Background
                // controls stay blocked, but neither the page nor sidebar should darken.
                for (x, y, expected) in [
                    (width - 10, 10, style::colors(&theme).background),
                    (8, height / 2, style::colors(&theme).sidebar),
                ] {
                    let offset = ((y * width + x) * 4) as usize;
                    assert_eq!(
                        &pixels[offset..offset + 4],
                        &expected.into_rgba8(),
                        "dialog must preserve background brightness ({theme}, {} at {x},{y})",
                        section.label(),
                    );
                }
                // Sample the panel's blank left padding, away from text and borders.
                let offset = ((height / 2 * width + width / 2 - 228) * 4) as usize;
                assert_eq!(
                    &pixels[offset..offset + 4],
                    &style::colors(&theme).surface.into_rgba8(),
                    "dialog panel must stay opaque ({theme}, {})",
                    section.label(),
                );
            }
            // Optional review output contains synthetic fixtures only, never farm data.
            if let Some(directory) = std::env::var_os("CRABFARM_UI_PREVIEW_DIR") {
                let path = std::path::PathBuf::from(directory).join(format!(
                    "{}-{width}x{height}-{}-{}.rgba",
                    match dialog {
                        Some(Dialog::Confirm(Confirmation::RepositoryTest(_, demo))) =>
                            format!("RepositoryTest-{demo}"),
                        Some(Dialog::Setup) => "Setup".into(),
                        Some(Dialog::JoinFarm) => "Join".into(),
                        Some(Dialog::Invite) => "Invite".into(),
                        Some(Dialog::NodeControl) => "NodeControl".into(),
                        Some(Dialog::JoinFarmConfirm) => "JoinConfirm".into(),
                        Some(Dialog::ChangeCache) => "ChangeCache".into(),
                        Some(Dialog::ChangeCacheConfirm) => "ChangeCacheConfirm".into(),
                        Some(Dialog::RouteEnable(enabled)) => format!("RouteEnable-{enabled}"),
                        Some(Dialog::Confirm(Confirmation::RouteInstall(enabled))) =>
                            format!("RouteInstall-{enabled}"),
                        Some(Dialog::Confirm(Confirmation::ClearCache)) => "ClearCache".into(),
                        Some(Dialog::Confirm(Confirmation::Startup(enabled))) =>
                            format!("Startup-{enabled}"),
                        Some(Dialog::Confirm(Confirmation::RepairStartup)) =>
                            "RepairStartup".into(),
                        Some(Dialog::Confirm(Confirmation::AlignUserPath)) =>
                            "AlignUserPath".into(),
                        Some(Dialog::Confirm(Confirmation::InstallUpdate)) =>
                            "InstallUpdate".into(),
                        None if tab == Tab::Settings =>
                            format!("Settings-{}", section.label().replace(' ', "-")),
                        None => tab.title().replace(' ', "-"),
                    },
                    if dark { "dark" } else { "light" },
                    accent.label().to_lowercase(),
                ));
                std::fs::write(path, &pixels).expect("write requested software-rendered preview");
            }
            drop(element);
            if let Some(saved) = saved_snapshot {
                ui.state.snapshot = saved;
            }
        }
    }
}

#[test]
fn modal_partial_redraws_preserve_background_pixels() {
    use iced::advanced::{Layout, graphics::Viewport};

    let dialogs = [
        Dialog::Setup,
        Dialog::JoinFarm,
        Dialog::JoinFarmConfirm,
        Dialog::ChangeCache,
        Dialog::ChangeCacheConfirm,
        Dialog::Invite,
        Dialog::NodeControl,
        Dialog::RouteEnable(true),
        Dialog::RouteEnable(false),
        Dialog::Confirm(Confirmation::RouteInstall(true)),
        Dialog::Confirm(Confirmation::RouteInstall(false)),
        Dialog::Confirm(Confirmation::ClearCache),
        Dialog::Confirm(Confirmation::Startup(true)),
        Dialog::Confirm(Confirmation::Startup(false)),
    ];
    let size = iced::Size::new(1080., 760.);
    let bounds = iced::Rectangle::with_size(size);
    let viewport = Viewport::with_physical_size(iced::Size::new(1080, 760), 1.);
    let damage = iced::Rectangle {
        x: 500.,
        y: 350.,
        width: 20.,
        height: 30.,
    };

    let mut ui = fixture();
    ui.state.tab = Tab::Machines;
    let snapshot = ui.state.snapshot.as_mut().unwrap();
    snapshot.in_farm = true;
    snapshot.can_invite = true;
    for dialog in dialogs {
        ui.state.dialog = Some(dialog);
        for dark in [false, true] {
            ui.state.theme = if dark {
                ThemeChoice::Dark
            } else {
                ThemeChoice::Light
            };
            ui.rebuild();
            let theme = ui.theme(ui.window).unwrap();
            let mut renderer = styled_renderer();
            let mut element = ui.view(ui.window);
            let mut tree = Tree::new(element.as_widget());
            let node = element.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(size, size),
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
                &bounds,
            );
            let background = style::colors(&theme).background;
            let mut pixels = tiny_skia::Pixmap::new(1080, 760).unwrap();
            let mut mask = tiny_skia::Mask::new(1080, 760).unwrap();
            renderer.draw(
                &mut pixels.as_mut(),
                &mut mask,
                &viewport,
                &[bounds],
                background,
            );
            // Cursor blinks and input hover changes redraw only part of the panel.
            // Pixels beneath or outside the modal must keep their original color.
            let before = pixels.pixel(290, 380).unwrap();
            for _ in 0..3 {
                renderer.draw(
                    &mut pixels.as_mut(),
                    &mut mask,
                    &viewport,
                    &[damage],
                    background,
                );
                assert_eq!(
                    pixels.pixel(290, 380).unwrap(),
                    before,
                    "modal background changed after a partial redraw ({theme})",
                );
            }
        }
    }
}

#[test]
fn real_pointer_events_navigate_and_modal_blocks_the_same_background_control() {
    use iced::advanced::{Layout, Shell};
    use iced::{Event, Point, Rectangle, mouse};
    let mut ui = fixture();
    let renderer = styled_renderer();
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

#[test]
fn settings_checkboxes_stay_in_one_row_and_support_keyboard_without_modal_actions() {
    use iced::advanced::{
        Layout,
        widget::{Id, Operation, operation::Focusable},
    };
    struct FocusCheckbox(&'static str);
    impl Operation for FocusCheckbox {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: iced::Rectangle, state: &mut dyn Focusable) {
            if id == Some(&Id::new(self.0)) {
                state.focus();
            }
        }
    }
    let mut ui = fixture();
    ui.state.tab = Tab::Settings;
    let renderer = styled_renderer();
    let mut checkbox_count = 0;
    for section in SettingsSection::ALL {
        ui.settings_section = section;
        for modal in [false, true] {
            for busy in [false, true] {
                ui.state.dialog = modal.then_some(Dialog::Setup);
                ui.state.busy = busy;
                ui.rebuild();
                for block in &ui.blocks {
                    let (Block::Checkbox {
                        label,
                        action,
                        enabled,
                        ..
                    }
                    | Block::CheckboxWithTooltip {
                        label,
                        action,
                        enabled,
                        ..
                    }) = block
                    else {
                        continue;
                    };
                    if !modal && !busy {
                        checkbox_count += 1;
                    }
                    let mut element = ui.render_blocks(std::slice::from_ref(block), false);
                    let mut tree = Tree::new(element.as_widget());
                    // At the 640px minimum window width, the sidebar, page padding
                    // and section padding leave 352px for a settings control.
                    let node = element.as_widget_mut().layout(
                        &mut tree,
                        &renderer,
                        &layout::Limits::new(iced::Size::ZERO, iced::Size::new(352., 2000.)),
                    );
                    assert!(node.size().height <= 22., "{label} must fit in one row");
                    element.as_widget_mut().operate(
                        &mut tree,
                        Layout::new(&node),
                        &renderer,
                        &mut FocusCheckbox(label),
                    );
                    let event = iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                        key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Space),
                        modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Space),
                        physical_key: iced::keyboard::key::Physical::Code(
                            iced::keyboard::key::Code::Space,
                        ),
                        location: iced::keyboard::Location::Standard,
                        modifiers: iced::keyboard::Modifiers::default(),
                        text: None,
                        repeat: false,
                    });
                    let mut messages = Vec::new();
                    element.as_widget_mut().update(
                        &mut tree,
                        &event,
                        Layout::new(&node),
                        iced::mouse::Cursor::Unavailable,
                        &renderer,
                        &mut iced::advanced::clipboard::Null,
                        &mut iced::advanced::Shell::new(&mut messages),
                        &node.bounds(),
                    );
                    assert_eq!(
                        messages.iter().filter(|message| matches!(message,
                            Message::Act(actual) if std::mem::discriminant(actual) == std::mem::discriminant(action)
                        )).count(),
                        usize::from(*enabled && !modal),
                        "{label}: busy={busy}, modal={modal}",
                    );
                }
            }
        }
    }
    assert_eq!(checkbox_count, if cfg!(windows) { 6 } else { 5 });
}

#[test]
fn empty_status_strip_collapses_and_a_notice_restores_it() {
    let mut ui = fixture();
    let renderer = styled_renderer();
    let size = iced::Size::new(640., 520.);
    let strip_height = |ui: &Dashboard| {
        let mut element = ui.view(ui.window);
        let mut tree = Tree::new(element.as_widget());
        let node =
            element
                .as_widget_mut()
                .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
        size.height - node.children()[0].size().height
    };
    assert_eq!(
        strip_height(&ui),
        0.,
        "empty status must not reserve a blank bar"
    );
    ui.state
        .set_message("Node restarted.", std::time::Instant::now());
    ui.rebuild();
    assert!(strip_height(&ui) > 0.);
    ui.state.set_message("", std::time::Instant::now());
    ui.rebuild();
    assert_eq!(strip_height(&ui), 0.);
}

#[test]
fn activity_cells_leave_wheel_scrolling_to_the_page() {
    use iced::advanced::{Layout, Shell};
    use iced::{Event, Rectangle, mouse};

    let ui = fixture();
    let blocks = [Block::JobRow {
        id: Some(crabfarm::proto::JobId([1; 16])),
        started_at: Some("2026-12-05 12:34:56 UTC+07:00".into()),
        cells: [
            "a-long-repository-name",
            "syn",
            "Local",
            "Succeeded",
            "1s ago",
            "1s",
            "—",
        ]
        .map(text_editor::Content::with_text),
    }];
    let renderer = styled_renderer();
    let mut element = ui.render_blocks(&blocks, false);
    let mut tree = Tree::new(element.as_widget());
    let size = iced::Size::new(640., f32::INFINITY);
    let node = element.as_widget_mut().layout(
        &mut tree,
        &renderer,
        &layout::Limits::new(iced::Size::ZERO, size),
    );
    let (row, origin) = find_job_row(&node, iced::Vector::ZERO).expect("job row");
    let viewport = Rectangle::with_size(iced::Size::new(640., 400.));

    for (column, cell) in row.children().iter().enumerate() {
        let cursor = mouse::Cursor::Available(cell.bounds().center() + origin);
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        element.as_widget_mut().update(
            &mut tree,
            &Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0., y: -32. },
            }),
            Layout::new(&node),
            cursor,
            &renderer,
            &mut iced::advanced::clipboard::Null,
            &mut shell,
            &viewport,
        );
        assert!(
            !shell.is_event_captured(),
            "column {column} swallowed the wheel"
        );
        assert!(
            messages.is_empty(),
            "column {column} published a scroll action"
        );
    }

    let mut messages = Vec::new();
    element.as_widget_mut().update(
        &mut tree,
        &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Layout::new(&node),
        mouse::Cursor::Available(row.children()[0].bounds().center() + origin),
        &renderer,
        &mut iced::advanced::clipboard::Null,
        &mut Shell::new(&mut messages),
        &viewport,
    );
    assert!(matches!(
        messages.as_slice(),
        [Message::Cell(0, 0, text_editor::Action::Click(_))]
    ));
}

#[test]
fn activity_timestamp_is_only_visible_in_start_time_hover_tooltip() {
    use iced::advanced::{Layout, Shell};
    use iced::{Event, Point, Rectangle, mouse};

    let ui = fixture();
    let timestamp = "2026-12-05 12:34:56 UTC+07:00";
    let blocks = [Block::JobRow {
        id: Some(crabfarm::proto::JobId([1; 16])),
        started_at: Some(timestamp.into()),
        cells: [
            "repo",
            "fixture",
            "Local",
            "Succeeded",
            "1h23m ago",
            "1s",
            "—",
        ]
        .map(text_editor::Content::with_text),
    }];
    let renderer = styled_renderer();
    let mut element = ui.render_blocks(&blocks, false);
    let mut tree = Tree::new(element.as_widget());
    let size = iced::Size::new(1080., 200.);
    let viewport = Rectangle::with_size(size);
    let node = element.as_widget_mut().layout(
        &mut tree,
        &renderer,
        &layout::Limits::new(iced::Size::ZERO, size),
    );
    assert!(
        element
            .as_widget_mut()
            .overlay(
                &mut tree,
                Layout::new(&node),
                &renderer,
                &viewport,
                iced::Vector::ZERO,
            )
            .is_none(),
        "exact timestamp must be hidden before hovering"
    );

    let (row, origin) = find_job_row(&node, iced::Vector::ZERO).expect("job row");
    let point = row.children()[4].bounds().center() + origin;
    let mut messages = Vec::new();
    for position in [point, Point::new(1., 1.)] {
        element.as_widget_mut().update(
            &mut tree,
            &Event::Mouse(mouse::Event::CursorMoved { position }),
            Layout::new(&node),
            mouse::Cursor::Available(position),
            &renderer,
            &mut iced::advanced::clipboard::Null,
            &mut Shell::new(&mut messages),
            &viewport,
        );
        let overlay = element.as_widget_mut().overlay(
            &mut tree,
            Layout::new(&node),
            &renderer,
            &viewport,
            iced::Vector::ZERO,
        );
        if position == point {
            let mut overlay = overlay.expect("hovering start time must reveal its timestamp");
            let node = overlay.as_overlay_mut().layout(&renderer, size);
            assert!(
                node.size().width > 120.,
                "tooltip must fit the full timestamp"
            );
            assert!(node.size().height > 0.);
        } else {
            assert!(overlay.is_none(), "moving away must hide the timestamp");
        }
    }
}

#[test]
fn farm_map_tiles_have_equal_heights_across_wrapped_rows() {
    use view::farm_map::FarmMachine;
    let machines = vec![
        FarmMachine {
            name: "PC".into(),
            role: MachineRole::Owner,
            local: true,
            connection: "Connected",
        },
        FarmMachine {
            name: "Office build workstation".into(),
            role: MachineRole::Member,
            local: false,
            connection: "Job connections failing",
        },
        FarmMachine {
            name: "W".repeat(64),
            role: MachineRole::Unknown,
            local: false,
            connection: "Offline",
        },
        FarmMachine {
            name: String::new(),
            role: MachineRole::NoFarm,
            local: true,
            connection: "Node status unavailable",
        },
    ];
    let blocks = [Block::FarmMap(machines)];
    let ui = fixture();
    let renderer = styled_renderer();
    for width in [344., 700.] {
        let mut element = ui.render_blocks(&blocks, false);
        let mut tree = Tree::new(element.as_widget());
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(iced::Size::ZERO, iced::Size::new(width, 1000.)),
        );
        let peers = node.children()[0].children()[0].children();
        assert_eq!(peers.len(), 4);
        let first = peers[0].children()[0].size();
        for peer in peers {
            assert_eq!(
                peer.children()[0].size(),
                first,
                "all node tiles must match at width {width}"
            );
            assert_eq!(
                peer.children()[1].size().height,
                24.,
                "connectors keep their height"
            );
        }
        assert_eq!(peers[0].bounds().y == peers[2].bounds().y, width == 700.);
    }
}

#[test]
fn back_to_top_appears_after_scrolling_and_can_be_clicked() {
    use iced::advanced::{
        Layout, Shell,
        widget::{Id, Operation, operation::Focusable},
    };
    use iced::{Event, Point, Rectangle, mouse};

    #[derive(Default)]
    struct BackToTop(Option<Rectangle>);
    impl Operation for BackToTop {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
            if id == Some(&Id::from("back-to-top")) {
                self.0 = Some(bounds);
            }
        }
    }

    let mut ui = fixture();
    ui.state.tab = Tab::Settings;
    ui.settings_section = SettingsSection::Cache;
    ui.rebuild();
    let renderer = styled_renderer();
    let size = iced::Size::new(640., 520.);
    let mut tree = Tree::new(ui.view(ui.window).as_widget());
    let mut element = ui.view(ui.window);
    let node =
        element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
    let mut before = BackToTop::default();
    element
        .as_widget_mut()
        .operate(&mut tree, Layout::new(&node), &renderer, &mut before);
    assert!(before.0.is_none());
    let mut messages = Vec::new();
    element.as_widget_mut().update(
        &mut tree,
        &Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0., y: -500. },
        }),
        Layout::new(&node),
        mouse::Cursor::Available(Point::new(580., 400.)),
        &renderer,
        &mut iced::advanced::clipboard::Null,
        &mut Shell::new(&mut messages),
        &Rectangle::with_size(size),
    );
    drop(element);
    for message in messages {
        let _ = ui.update(message);
    }
    let mut element = ui.view(ui.window);
    tree.diff(element.as_widget());
    let node =
        element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
    let mut after = BackToTop::default();
    element
        .as_widget_mut()
        .operate(&mut tree, Layout::new(&node), &renderer, &mut after);
    let bounds = after.0.expect("back-to-top should appear after scrolling");
    assert!(bounds.x > size.width / 2. && bounds.y > size.height / 2.);
    let cursor = mouse::Cursor::Available(bounds.center());
    let mut messages = Vec::new();
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        element.as_widget_mut().update(
            &mut tree,
            &Event::Mouse(event),
            Layout::new(&node),
            cursor,
            &renderer,
            &mut iced::advanced::clipboard::Null,
            &mut Shell::new(&mut messages),
            &Rectangle::with_size(size),
        );
    }
    assert!(!messages.is_empty(), "back-to-top must respond to clicks");
    drop(element);
    for message in messages {
        let _ = ui.update(message);
    }
    let mut element = ui.view(ui.window);
    tree.diff(element.as_widget());
    let node =
        element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &layout::Limits::new(size, size));
    let mut after_click = BackToTop::default();
    element
        .as_widget_mut()
        .operate(&mut tree, Layout::new(&node), &renderer, &mut after_click);
    assert!(
        after_click.0.is_none(),
        "back-to-top should hide after activation"
    );
}

#[test]
fn overview_session_is_one_card_with_activity_last() {
    let mut ui = fixture();
    let snapshot = ui.state.snapshot.as_mut().unwrap();
    snapshot.in_farm = true;
    snapshot.running = true;
    snapshot.local = Some(crabfarm::proto::Status {
        node_id: crabfarm::proto::NodeId([0; 16]),
        node_name: "fixture".into(),
        host_triple: "fixture".into(),
        slots_total: 1,
        slots_busy: 0,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    });
    let peer_id = crabfarm::proto::NodeId([1; 16]);
    snapshot.peers.push((
        crabfarm::proto::PeerInfo {
            node_id: peer_id,
            node_name: "peer".into(),
            addrs: vec![],
            last_seen: 0,
        },
        snapshot.local.clone(),
    ));
    snapshot.counters.push((
        format!("reach.{}", peer_id.to_hex()),
        crabfarm::node::Reach::Failing.code(),
    ));
    ui.rebuild();
    let start = ui.blocks.iter().position(|block| matches!(block, Block::Text { content, .. } if content.text() == "Since this node started")).unwrap();
    let activity = ui.blocks.iter().position(|block| matches!(block, Block::Buttons(actions) if actions.iter().any(|(label, action, enabled)| *label == "View activity" && matches!(action, Action::Tab(Tab::Activity)) && *enabled))).unwrap();
    let attention = ui.blocks.iter().position(|block| matches!(block, Block::Buttons(actions) if actions.iter().any(|(_, action, _)| matches!(action, Action::SettingsSection(SettingsSection::MachineSetup))))).unwrap();
    assert!(
        attention < start,
        "connection guidance belongs with readiness"
    );
    assert_eq!(
        activity + 1,
        ui.blocks.len(),
        "Activity is the final action"
    );
    let last_metric = ui
        .blocks
        .iter()
        .rposition(|block| matches!(block, Block::MachineMetrics(_)))
        .unwrap();
    let renderer = styled_renderer();
    let mut element = ui.render_blocks(&ui.blocks, false);
    let mut tree = Tree::new(element.as_widget());
    let node = element.as_widget_mut().layout(
        &mut tree,
        &renderer,
        &layout::Limits::new(iced::Size::ZERO, iced::Size::new(640., 2000.)),
    );
    assert_eq!(
        node.children().len(),
        5,
        "title, description, readiness, chart, and a single session card"
    );
    assert!(
        activity > last_metric,
        "Activity belongs after the session metrics"
    );
    assert!(
        ui.blocks[start + 1..activity]
            .iter()
            .all(|block| !matches!(block, Block::Text { size, .. } if *size == 20.)),
        "subheadings must stay within the session card"
    );
}

#[test]
fn saved_repositories_share_one_section_at_compact_and_desktop_widths() {
    let mut ui = fixture();
    ui.state.tab = Tab::Repositories;
    for name in ["first", "second"] {
        ui.state
            .snapshot
            .as_mut()
            .unwrap()
            .repositories
            .push(crabfarm::repositories::Repository {
                path: std::path::absolute(name).unwrap(),
                enabled: true,
                available: true,
                coordinator: None,
            });
    }
    ui.rebuild();
    let start = ui
        .blocks
        .iter()
        .position(
            |b| matches!(b, Block::Text { content, .. } if content.text() == "Saved repositories"),
        )
        .unwrap();
    let end = ui.blocks.len();
    let renderer = styled_renderer();
    for width in [392., 920.] {
        let mut element = ui.render_blocks_at(&ui.blocks[start..end], false, start);
        let mut tree = Tree::new(element.as_widget());
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(iced::Size::ZERO, iced::Size::new(width, 2000.)),
        );
        assert_eq!(node.children().len(), 1, "one shared inventory section");
    }
}
