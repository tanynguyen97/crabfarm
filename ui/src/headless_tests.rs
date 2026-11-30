//! Real Kit layout/event tests with an isolated backend request queue.
use crate::{
    Dashboard,
    backend::{Reply, Request, Snapshot},
    model::{Tab, ThemeChoice},
    state::{Confirmation, Dialog, Failure, State, WorkerReply},
};
use gpui_kit::component::{ActiveTheme, ThemeMode, input::InputState};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AppContext, Bounds, Entity, Point, TestAppContext, WindowBounds, WindowOptions, px, size,
};

type Fixture = (
    gpui_kit::AnyWindowHandle,
    Entity<Dashboard>,
    std::sync::mpsc::Receiver<Request>,
    std::sync::mpsc::Sender<WorkerReply>,
);

fn fixture(cx: &mut TestAppContext, width: f32, height: f32) -> Fixture {
    let (mut state, requests, replies) = State::for_test();
    state.snapshot = Some(snapshot(false));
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
    (handle, view, requests, replies)
}

#[gpui_kit::test]
fn running_farm_reports_capacity_and_keeps_controls_reachable(cx: &mut TestAppContext) {
    use crabfarm::proto::{NodeId, PeerInfo, Status};

    let (handle, view, requests, replies) = fixture(cx, 640., 520.);
    let mut farm = snapshot(true);
    let local = Status {
        node_id: NodeId([1; 16]),
        node_name: "Local workstation".into(),
        host_triple: "x86_64-pc-windows-msvc".into(),
        slots_total: 8,
        slots_busy: 2,
        queue_len: 0,
        speed: 100,
        toolchains: vec![],
        targets: vec![],
        accepting: true,
    };
    let peer = Status {
        node_id: NodeId([2; 16]),
        node_name: "Remote workstation".into(),
        ..local.clone()
    };
    farm.running = true;
    farm.local = Some(local);
    farm.peers.push((
        PeerInfo {
            node_id: peer.node_id,
            node_name: peer.node_name.clone(),
            addrs: vec![],
            last_seen: 0,
        },
        Some(peer),
    ));
    replies.send(Ok(Reply::Snapshot(farm))).unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        let overview = view.read(cx).state.overview();
        assert!(overview.ready);
        assert_eq!((overview.connected, overview.slots), (1, 6));
        assert!(window.find("stop").visible());
        window.click("machines", cx);
        assert!(view.read(cx).state.tab == Tab::Machines);
        assert!(window.find("invite").visible());
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

fn snapshot(in_farm: bool) -> Box<Snapshot> {
    Box::new(Snapshot {
        in_farm,
        can_invite: in_farm,
        running: false,
        autostart: None,
        local: None,
        peers: vec![],
        counters: vec![],
        settings: Default::default(),
    })
}

fn near(a: gpui_kit::Pixels, b: gpui_kit::Pixels) {
    assert!((a - b).abs() <= px(1.), "layout mismatch: {a:?} vs {b:?}");
}

#[gpui_kit::test]
fn sidebar_actions_stay_above_status_at_minimum_size(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.message =
                "Operation failed. Run crabfarm doctor for setup details.".into();
            cx.notify();
        });
        window.render_frame(cx);
        let sidebar = window.find("sidebar").bounds();
        let setup = window.find("setup");
        assert!(setup.visible());
        assert!(
            setup.bounds().bottom() <= sidebar.bottom(),
            "setup action overlaps the status bar: {:?} outside {sidebar:?}",
            setup.bounds()
        );
        window.click("setup", cx);
        assert!(matches!(view.read(cx).state.dialog, Some(Dialog::Setup)));
        window.scroll(
            "dialog-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-600.))),
            cx,
        );
        window.click("dialog-cancel", cx);
        for i in 0..6 {
            let button = window.find(format!("tab-{i}"));
            assert!(button.visible());
            assert!(button.bounds().bottom() <= sidebar.bottom());
        }
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_scroll_reaches_bottom_without_moving_sidebar_actions(cx: &mut TestAppContext) {
    let (handle, _, requests, _) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("tab-5", cx);
        let actions = window.find("sidebar-actions").bounds();
        let viewport = window.find("page-scroll").bounds();
        window.scroll(
            "page-scroll",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-1200.))),
            cx,
        );
        let startup = window.find("startup-disable");
        assert!(
            startup.visible(),
            "Settings bottom remains clipped after scrolling"
        );
        assert!(startup.bounds().top() >= viewport.top());
        assert!(startup.bounds().bottom() <= viewport.bottom());
        assert_eq!(window.find("sidebar-actions").bounds(), actions);
        window.scroll(
            "page-scroll",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(1200.))),
            cx,
        );
        assert!(window.find("system").visible());
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn configured_farm_without_startup_support_shows_start_but_disables_startup(
    cx: &mut TestAppContext,
) {
    let (handle, view, requests, replies) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        replies.send(Ok(Reply::Snapshot(snapshot(true)))).unwrap();
        view.update(cx, |dashboard, cx| {
            dashboard.tick(window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("setup").is_none());
        assert_ne!(window.find("start").disabled(), Some(true));
        window.click("tab-5", cx);
        assert_eq!(window.find("startup-enable").disabled(), Some(true));
        assert_eq!(window.find("startup-disable").disabled(), Some(true));
        assert!(requests.try_recv().is_err());
        window.click("tab-4", cx);
        window.click("diagnose", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Diagnostics)));
        assert_eq!(window.find("diagnose").disabled(), Some(true));
        replies.send(Err(Failure::Operation)).unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert!(!view.read(cx).state.busy);
        assert!(window.try_find("setup").is_none());
        assert!(window.find("start").visible());
        window.click("refresh", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        replies.send(Err(Failure::Snapshot)).unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert!(view.read(cx).state.snapshot.is_none());
        assert!(window.try_find("start").is_none());
        assert!(window.try_find("setup").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn all_tabs_have_centered_content_at_supported_sizes(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 1440., 900.);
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
    let (handle, view, requests, _) = fixture(cx, 1080., 760.);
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
    let (handle, view, requests, _) = fixture(cx, 640., 520.);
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
    let (handle, view, _, _) = fixture(cx, 1080., 760.);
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
