//! Real Kit layout/event tests with an isolated backend request queue.
use crate::{
    Dashboard,
    backend::Request,
    model::{Tab, ThemeChoice},
    state::{Confirmation, Dialog, State},
};
use gpui_kit::component::{ActiveTheme, ThemeMode, input::InputState};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AppContext, Bounds, Entity, Point, TestAppContext, WindowBounds, WindowOptions, px, size,
};

fn fixture(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
) -> (
    gpui_kit::AnyWindowHandle,
    Entity<Dashboard>,
    std::sync::mpsc::Receiver<Request>,
) {
    let (state, requests) = State::for_test();
    let (handle, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(width), px(height)),
                })),
                ..Default::default()
            },
            cx,
            |window, cx| {
                cx.new(|cx| Dashboard {
                    state,
                    name: cx.new(|cx| InputState::new(window, cx).placeholder("Machine name")),
                    address: cx
                        .new(|cx| InputState::new(window, cx).placeholder("desktop.tailnet:47070")),
                    join_code: None,
                    _task: None,
                    #[cfg(windows)]
                    tray: None,
                })
            },
        )
        .unwrap()
    });
    (handle, view, requests)
}

fn near(a: gpui_kit::Pixels, b: gpui_kit::Pixels) {
    assert!((a - b).abs() <= px(1.), "layout mismatch: {a:?} vs {b:?}");
}

#[gpui_kit::test]
fn all_tabs_have_centered_content_at_supported_sizes(cx: &mut TestAppContext) {
    let (handle, view, requests) = fixture(cx, 1440., 900.);
    for (width, height) in [(1440., 900.), (1080., 760.), (640., 520.)] {
        cx.simulate_window_resize(handle, size(px(width), px(height)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            for (index, tab) in Tab::ALL.into_iter().enumerate() {
                window.click(format!("tab-{index}"), cx);
                assert!(view.read(cx).state.tab == tab);
                let scroll = window.find("page-scroll").bounds();
                let content = window.find("page-content").bounds();
                near(content.center().x, scroll.center().x);
                assert!(content.left() >= scroll.left() + px(23.));
                assert!(content.right() <= scroll.right() - px(23.));
                assert!(content.size.width <= px(881.));
                for i in 0..6 {
                    let button = window.find(format!("tab-{i}"));
                    assert!(button.visible(), "tab {i} clipped at {width}x{height}");
                    assert!(button.bounds().bottom() <= px(height));
                }
            }
        })
        .unwrap();
    }
    assert!(
        requests.try_recv().is_err(),
        "navigation must not trigger backend work"
    );
}

#[gpui_kit::test]
fn confirmation_is_centered_and_blocks_background_actions(cx: &mut TestAppContext) {
    let (handle, view, requests) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("tab-3", cx);
        window.click("cache-clear", cx);
        assert!(matches!(
            view.read(cx).state.dialog,
            Some(Dialog::Confirm(Confirmation::ClearCache))
        ));
        let overlay = window.find("dialog-overlay").bounds();
        let body = window.find("dialog-body").bounds();
        near(body.center().x, overlay.center().x);
        near(body.center().y, overlay.center().y);
        assert!(body.size.width <= px(460.));
        assert_eq!(window.find("tab-0").disabled(), Some(true));
        window.click("tab-0", cx);
        assert!(view.read(cx).state.tab == Tab::Cache);
        assert!(requests.try_recv().is_err());
        window.click("dialog-cancel", cx);
        assert!(view.read(cx).state.dialog.is_none());
        window.click("cache-clear", cx);
        window.click("confirm", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::ClearCache)));
        assert!(view.read(cx).state.dialog.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn setup_inputs_focus_edit_and_submit_without_real_backend(cx: &mut TestAppContext) {
    let (handle, view, requests) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("setup", cx);
        assert_eq!(window.find("machine-name").focused(), Some(true));
        window.input("Test desktop", cx);
        window.click("join-code", cx);
        window.input("throwaway-test-code", cx);
        assert_eq!(window.find("join-code").focused(), Some(true));
        assert_ne!(
            window.find("join-code").value(),
            Some("throwaway-test-code")
        );
        let body = window.find("dialog-body").bounds();
        assert!(
            body.top() >= px(0.),
            "setup dialog extends above window: {body:?}"
        );
        assert!(
            body.bottom() <= px(520.),
            "setup dialog extends below window: {body:?}"
        );
        assert!(window.find("setup-submit").visible());
        window.scroll(
            "dialog-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-600.))),
            cx,
        );
        let cancel = window.find("dialog-cancel");
        assert!(cancel.visible());
        assert!(cancel.bounds().bottom() <= px(520.));
        window.click("setup-submit", cx);
        match requests.try_recv().unwrap() {
            Request::Setup { name, code } => {
                assert_eq!(name, "Test desktop");
                assert_eq!(&*code, "throwaway-test-code");
            }
            _ => panic!("wrong setup request"),
        }
        assert!(view.read(cx).join_code.is_none());
        assert!(window.try_find("join-code").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn theme_buttons_apply_actual_theme_and_survive_resize(cx: &mut TestAppContext) {
    let (handle, view, _) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("tab-5", cx);
        window.click("dark", cx);
        assert!(view.read(cx).state.theme == ThemeChoice::Dark);
        assert_eq!(cx.theme().mode, ThemeMode::Dark);
        window.click("light", cx);
        assert_eq!(cx.theme().mode, ThemeMode::Light);
        window.click("system", cx);
        assert!(view.read(cx).state.theme == ThemeChoice::System);
        assert_eq!(window.find_by_label("System").label(), Some("System"));
    })
    .unwrap();
    cx.simulate_window_scale_factor_change(handle, 1.5);
    cx.simulate_window_resize(handle, size(px(640.), px(520.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("dark", cx);
        assert_eq!(cx.theme().mode, ThemeMode::Dark);
    })
    .unwrap();
}
