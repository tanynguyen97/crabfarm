//! Real Kit layout/event tests with an isolated backend request queue.
use super::{Action, Dashboard};
use crate::{
    backend::{Reply, Request, Snapshot},
    model::{Tab, ThemeChoice},
    state::{Confirmation, Dialog, Failure, State, WorkerReply},
};
use crabfarm::config::BuildMode;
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

#[gpui_kit::test]
fn status_text_can_be_selected_and_copied(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.message = "Copy this status".into();
            cx.notify();
        });
        window.render_frame(cx);
        let bounds = window.find("status-message").bounds();
        window.drag(
            gpui_kit::point(bounds.left() + px(1.), bounds.top() + px(10.)),
            gpui_kit::point(bounds.right() - px(1.), bounds.top() + px(10.)),
            cx,
        );
        assert_eq!(
            gpui_kit::base::TextSelection::selected_text(window, cx).trim(),
            "Copy this status"
        );
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-c"
            } else {
                "ctrl-c"
            },
            cx,
        );
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap().trim(),
            "Copy this status"
        );
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn build_scheduling_is_configurable_without_starting_or_stopping_node(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 1200.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.act(Action::Tab(Tab::Settings), window, cx);
        });
        window.render_frame(cx);
        assert!(window.within("build-mode").find(1usize).visible());
        assert_eq!(
            window.within("build-mode").find(0usize).checked(),
            Some(true)
        );
        assert_eq!(
            window.within("build-mode").find(1usize).checked(),
            Some(false)
        );
        assert!(
            requests.try_recv().is_err(),
            "navigation must not save settings"
        );
        window.within("build-mode").click(0usize, cx);
        assert!(
            requests.try_recv().is_err(),
            "selected mode must not save again"
        );
        window.within("build-mode").click(1usize, cx);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::BuildMode(BuildMode::PreferRemote))
        ));
        assert_eq!(
            window.within("build-mode").find(1usize).disabled(),
            Some(true)
        );
    })
    .unwrap();
    let mut saved = snapshot(false);
    saved.settings.prefer_remote = true;
    replies
        .send(Ok(Reply::Done(
            "Build scheduling saved. Restart the node to apply the change.",
        )))
        .unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        assert!(view.read(cx).state.message.contains("Restart the node"));
    })
    .unwrap();
    replies.send(Ok(Reply::Snapshot(saved))).unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert_eq!(
            window.within("build-mode").find(1usize).checked(),
            Some(true)
        );
        assert_eq!(
            window.within("build-mode").find(0usize).checked(),
            Some(false)
        );
        window.within("build-mode").click(0usize, cx);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::BuildMode(BuildMode::Automatic))
        ));
    })
    .unwrap();
}

#[gpui_kit::test]
fn prefer_local_radio_saves_and_displays_third_mode(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 1200.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.act(Action::Tab(Tab::Settings), window, cx)
        });
        window.render_frame(cx);
        assert_eq!(
            window.within("build-mode").find(2usize).checked(),
            Some(false)
        );
        window.within("build-mode").click(2usize, cx);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::BuildMode(BuildMode::PreferLocal))
        ));
    })
    .unwrap();
    let mut saved = snapshot(false);
    saved.settings.build_mode = Some(BuildMode::PreferLocal);
    replies.send(Ok(Reply::Snapshot(saved))).unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert_eq!(
            window.within("build-mode").find(2usize).checked(),
            Some(true)
        );
        assert_eq!(
            window.within("build-mode").find(0usize).checked(),
            Some(false)
        );
        assert_eq!(
            window.within("build-mode").find(1usize).checked(),
            Some(false)
        );
        window.within("build-mode").click(2usize, cx);
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn adaptive_mode_can_be_selected_from_settings(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 1200.);
    replies.send(Ok(Reply::Snapshot(snapshot(false)))).unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.tick(window, cx);
            dashboard.act(Action::Tab(Tab::Settings), window, cx);
        });
        window.render_frame(cx);
        window.within("build-mode").click(3usize, cx);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::BuildMode(BuildMode::Adaptive))
        ));
    })
    .unwrap();
}

#[gpui_kit::test]
fn scheduling_controls_require_snapshot_and_failed_save_keeps_saved_value(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 1200.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.snapshot = None;
            dashboard.act(Action::Tab(Tab::Settings), window, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("build-mode").is_none());
        assert!(requests.try_recv().is_err());
        view.update(cx, |dashboard, cx| {
            dashboard.state.snapshot = Some(snapshot(false));
            cx.notify();
        });
        window.render_frame(cx);
        window.within("build-mode").click(1usize, cx);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::BuildMode(BuildMode::PreferRemote))
        ));
    })
    .unwrap();
    replies.send(Err(Failure::Operation)).unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert!(
            !view
                .read(cx)
                .state
                .snapshot
                .as_ref()
                .unwrap()
                .settings
                .prefer_remote
        );
        assert_eq!(
            window.within("build-mode").find(0usize).checked(),
            Some(true)
        );
        assert!(view.read(cx).state.message.contains("Operation failed"));
        assert!(requests.try_recv().is_err());
        window.within("build-mode").click(1usize, cx);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::BuildMode(BuildMode::PreferRemote))
        ));
    })
    .unwrap();
}

#[gpui_kit::test]
fn routing_readiness_and_setup_checks_are_visible_at_minimum_size(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.act(Action::Tab(Tab::Projects), window, cx);
        });
        window.render_frame(cx);
        let viewport = window.find("page-scroll").bounds();
        let summary = window.find("routing-readiness").bounds();
        assert!(summary.top() >= viewport.top());
        assert!(summary.bottom() <= viewport.bottom());
        assert!(window.find("diagnose").visible());
        assert!(window.find("diagnose").bounds().bottom() <= viewport.bottom());
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn cargo_routing_follows_machines_and_includes_diagnostics(cx: &mut TestAppContext) {
    // Keep the worker reply channel alive while checking the in-flight request.
    let (handle, view, requests, _replies) = fixture(cx, 1080., 1200.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("tab-2", cx);
        assert_eq!(view.read(cx).state.tab.title(), "Cargo routing");
        assert_eq!(Tab::ALL.len(), 6, "Diagnostics shares the routing page");
        assert!(window.find("route-install").visible());
        assert!(window.find("route-project").visible());
        assert!(window.find("route-check").visible());
        assert!(window.find("diagnose").visible());
        assert!(
            requests.try_recv().is_err(),
            "navigation must not run setup"
        );
        window.click("diagnose", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Diagnostics)));
        window.render_frame(cx);
        assert_eq!(window.find("diagnose").disabled(), Some(true));
        assert!(view.read(cx).state.busy);
        window.click("diagnose", cx);
        assert!(
            requests.try_recv().is_err(),
            "busy diagnostics must not submit twice"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn overview_chart_fits_minimum_window_without_scrolling(cx: &mut TestAppContext) {
    let (handle, _, requests, _) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let viewport = window.find("page-scroll").bounds();
        let chart = window.find("running-jobs-chart").bounds();
        assert!(
            chart.bottom() <= viewport.bottom(),
            "Overview buries live work below the fold: {chart:?} outside {viewport:?}"
        );
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn diagnostic_text_is_copyable_but_not_editable(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.findings.push(crabfarm::doctor::Finding {
                level: crabfarm::doctor::Level::Warn,
                text: "Fixture connection issue".into(),
                hint: None,
                fix: None,
            });
            dashboard.act(Action::Tab(Tab::Projects), window, cx);
        });
        window.render_frame(cx);
        window.scroll(
            "page-scroll",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-1000.))),
            cx,
        );
        let bounds = window.find(("diagnostic-text", 0usize)).bounds();
        window.drag(
            gpui_kit::point(bounds.left() + px(1.), bounds.top() + px(10.)),
            gpui_kit::point(bounds.right() - px(1.), bounds.top() + px(10.)),
            cx,
        );
        assert_eq!(
            gpui_kit::base::TextSelection::selected_text(window, cx).trim(),
            "Fixture connection issue"
        );
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-c"
            } else {
                "ctrl-c"
            },
            cx,
        );
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap().trim(),
            "Fixture connection issue"
        );
        window.press("backspace", cx);
        assert_eq!(
            view.read(cx).state.findings[0].text,
            "Fixture connection issue"
        );
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn revealed_invitation_stays_out_of_general_text_selection(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            let snapshot = dashboard.state.snapshot.as_mut().unwrap();
            snapshot.in_farm = true;
            snapshot.can_invite = true;
            dashboard.open_dialog(Dialog::Invite, window, cx);
            dashboard.state.invite = "fixture-secret-code".to_string().into();
            dashboard.state.reveal = true;
            cx.notify();
        });
        window.render_frame(cx);
        let bounds = window.find("invite-code-display").bounds();
        window.drag(
            gpui_kit::point(bounds.left() + px(13.), bounds.top() + px(22.)),
            gpui_kit::point(bounds.right() - px(13.), bounds.top() + px(22.)),
            cx,
        );
        assert!(
            !gpui_kit::base::TextSelection::selected_text(window, cx)
                .contains("fixture-secret-code")
        );
        window.click("invite-copy", cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "fixture-secret-code"
        );
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn routing_setup_is_explicit_and_check_is_worker_backed(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 900., 1000.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.project.update(cx, |input, cx| {
                input.set_value("C:/fixture/repo", window, cx)
            });
            dashboard.act(Action::Tab(Tab::Projects), window, cx);
        });
        window.render_frame(cx);
        assert!(
            requests.try_recv().is_err(),
            "opening routing page cannot change PATH or registration"
        );
        window.click("route-install", cx);
        assert!(
            requests.try_recv().is_err(),
            "installation needs confirmation"
        );
        window.render_frame(cx);
        window.click("confirm", cx);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::RouteInstall(true))
        ));
    })
    .unwrap();
    replies
        .send(Ok(Reply::RouteMessage("Fixture install complete".into())))
        .unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        window.scroll(
            "page-scroll",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-300.))),
            cx,
        );
        window.click("route-check", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::RouteCheck(path)) if path == std::path::Path::new("C:/fixture/repo")));
    }).unwrap();
    replies
        .send(Ok(Reply::Route(crabfarm::route::Status {
            installed: true,
            registered: true,
            on_path: false,
            ..Default::default()
        })))
        .unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        assert!(view.read(cx).state.message.contains("not first"));
        window.render_frame(cx);
        window.click("route-enable", cx);
        assert!(requests.try_recv().is_err());
        window.render_frame(cx);
        window.click("route-confirm", cx);
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::RouteEnable { enabled: true, .. })
        ));
    })
    .unwrap();
}

#[gpui_kit::test]
fn repository_browse_uses_native_folder_picker(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 900., 1000.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.act(Action::Tab(Tab::Projects), window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("route-browse").visible());
        window.click("route-browse", cx);
        assert!(
            requests.try_recv().is_err(),
            "browsing must not enable or check a repository"
        );
    })
    .unwrap();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(!options.files);
        assert!(options.directories);
        assert!(!options.multiple);
        Some(vec![std::path::PathBuf::from("C:/fixture/repo")])
    });
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).project.read(cx).value().as_str(),
            "C:/fixture/repo"
        );
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[cfg(windows)]
#[gpui_kit::test]
fn tray_shortcuts_preserve_dialogs_and_refresh_through_worker(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.dialog = Some(Dialog::Setup);
            for tab in Tab::ALL {
                dashboard.tray_action(crate::tray::TrayAction::Page(tab), window, cx);
                assert!(dashboard.state.tab == tab);
                assert!(matches!(dashboard.state.dialog, Some(Dialog::Setup)));
                assert!(requests.try_recv().is_err());
            }
            dashboard.tray_action(crate::tray::TrayAction::Refresh, window, cx);
            assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
            assert!(matches!(dashboard.state.dialog, Some(Dialog::Setup)));
        });
    })
    .unwrap();
}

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
                    text_focus: cx.focus_handle(),
                    text_index: Default::default(),
                    expanded_peers: Default::default(),
                    project: cx
                        .new(|cx| InputState::new(window, cx).placeholder("Repository directory")),
                    activity_page: 0,
                    job_filters: Default::default(),
                    job_search: Dashboard::job_search(window, cx),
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
    farm.counters = vec![("running_local".into(), 3), ("running_remote".into(), 4)];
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
        let state = &view.read(cx).state;
        let counts = state.job_history.bins(state.sampled_at)[59].unwrap();
        assert_eq!((counts.local, counts.remote, counts.serving), (3, 4, 2));
        assert!(window.find("running-jobs-chart").bounds().size.width > px(0.));
        assert!(window.find("stop").visible());
        assert!(window.try_find("invite").is_none());
        assert!(window.try_find("routing-overview").is_none());
        window.click("machines", cx);
        assert!(view.read(cx).state.tab == Tab::Machines);
        assert!(window.find("invite").visible());
        assert!(requests.try_recv().is_err());

        assert!(window.try_find(("peer-details-content", 0usize)).is_none());
        window.click("peer-details-0", cx);
        assert!(window.find(("peer-details-content", 0usize)).visible());
        window.click("peer-details-0", cx);
        assert!(window.try_find(("peer-details-content", 0usize)).is_none());
        assert!(
            requests.try_recv().is_err(),
            "expanding details is presentation-only"
        );

        window.click("tab-0", cx);
        view.update(cx, |dashboard, cx| {
            // Known but offline machines must not suppress the empty-farm CTA.
            dashboard.state.snapshot.as_mut().unwrap().peers[0].1 = None;
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.find("invite").visible());
        window.click("invite", cx);
        assert!(matches!(view.read(cx).state.dialog, Some(Dialog::Invite)));
    })
    .unwrap();
}

#[gpui_kit::test]
fn unavailable_status_clears_running_jobs_chart(cx: &mut TestAppContext) {
    let (handle, view, _, replies) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, _| {
            dashboard.state.job_history.record(
                dashboard.state.sampled_at,
                crate::activity::Counts {
                    local: 2,
                    ..Default::default()
                },
            );
        });
        replies.send(Err(Failure::Snapshot)).unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        let state = &view.read(cx).state;
        assert!(
            state
                .job_history
                .bins(state.sampled_at)
                .iter()
                .all(Option::is_none)
        );
        assert!(window.find("running-jobs-chart").visible());
    })
    .unwrap();
}

fn snapshot(in_farm: bool) -> Box<Snapshot> {
    Box::new(Snapshot {
        jobs: Some(vec![]),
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

#[gpui_kit::test]
fn recent_jobs_use_compact_aligned_columns(cx: &mut TestAppContext) {
    use crabfarm::proto::{JobActivity, JobDestination, JobId, JobState, NodeId, Status};
    let (handle, view, _, _) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.tab = Tab::Activity;
            let farm = dashboard.state.snapshot.as_mut().unwrap();
            farm.local = Some(Status {
                node_id: NodeId([1; 16]),
                node_name: "Local".into(),
                host_triple: String::new(),
                slots_total: 8,
                slots_busy: 0,
                queue_len: 0,
                speed: 100,
                toolchains: vec![],
                targets: vec![],
                accepting: true,
            });
            farm.jobs = Some(
                (0..2)
                    .map(|i| JobActivity {
                        job_id: JobId([i; 16]),
                        crate_name: format!("crate_{i}"),
                        started_unix_ms: 1_700_000_000_000,
                        elapsed_ms: 1234,
                        destination: Some(if i == 0 {
                            JobDestination::Local
                        } else {
                            JobDestination::Cache
                        }),
                        state: JobState::Succeeded,
                        local_reason: None,
                    })
                    .collect(),
            );
            cx.notify();
        });
        window.render_frame(cx);
        let header = window.find("jobs-table-header").bounds();
        let first = window.find(("job-row", 0usize)).bounds();
        let second = window.find(("job-row", 1usize)).bounds();
        assert!(first.size.height <= px(36.), "rows should be compact");
        assert_eq!(header.origin.x, first.origin.x);
        assert_eq!(first.origin.x, second.origin.x);
        assert_eq!(first.size.width, second.size.width);
        assert_eq!(
            first.bottom(),
            second.origin.y,
            "rows must have no card gaps"
        );
        window.click("jobs-destination-1", cx);
        window.render_frame(cx);
        assert!(window.try_find(("job-row", 1usize)).is_none());
        assert!(view.read(cx).job_filters.destination == crate::activity::DestinationFilter::Local);
        window.click("jobs-status-3", cx);
        window.render_frame(cx);
        assert!(window.try_find(("job-row", 0usize)).is_none());
        window.click("jobs-clear", cx);
        window.render_frame(cx);
        assert!(window.try_find(("job-row", 1usize)).is_some());
        view.update(cx, |dashboard, _| dashboard.activity_page = 1);
        window.click("jobs-search", cx);
        window.input("CRATE_1", cx);
        assert_eq!(
            view.read(cx).job_search.read(cx).value().as_str(),
            "CRATE_1"
        );
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(view.read(cx).activity_page, 0);
        assert!(window.try_find(("job-row", 1usize)).is_none());
        assert!(window.try_find(("job-row", 0usize)).is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn wheel_over_activity_table_scrolls_page_without_sliding_columns(cx: &mut TestAppContext) {
    use crabfarm::proto::{JobActivity, JobDestination, JobId, JobState, NodeId, Status};
    let (handle, view, _, _) = fixture(cx, 900., 760.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.tab = Tab::Activity;
            let farm = dashboard.state.snapshot.as_mut().unwrap();
            farm.local = Some(Status {
                node_id: NodeId([1; 16]),
                node_name: "Local".into(),
                host_triple: String::new(),
                slots_total: 8,
                slots_busy: 0,
                queue_len: 0,
                speed: 100,
                toolchains: vec![],
                targets: vec![],
                accepting: true,
            });
            farm.jobs = Some(
                (0..100)
                    .map(|i| JobActivity {
                        job_id: JobId([i as u8; 16]),
                        crate_name: format!("crate_{i}"),
                        started_unix_ms: 1_700_000_000_000,
                        elapsed_ms: 1234,
                        destination: Some(JobDestination::Local),
                        state: JobState::Succeeded,
                        local_reason: None,
                    })
                    .collect(),
            );
            cx.notify();
        });
        window.render_frame(cx);
        let header = window.find("jobs-table-header").bounds();
        let first = window.find(("job-row", 0usize)).bounds();
        window.scroll(
            ("job-row", 0usize),
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-240.))),
            cx,
        );
        let scrolled = window.find(("job-row", 0usize)).bounds();
        assert!(
            scrolled.top() < first.top(),
            "wheel over the table must scroll the page: {first:?} -> {scrolled:?}"
        );
        assert_eq!(
            scrolled.left(),
            first.left(),
            "wheel-down must not slide the table sideways"
        );
        assert_eq!(
            window.find("jobs-table-header").bounds().left(),
            header.left(),
            "header must stay aligned with the rows"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn empty_farm_invites_work_before_starting_node(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 760.);
    replies.send(Ok(Reply::Snapshot(snapshot(true)))).unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        window.click("invite", cx);
        assert!(matches!(view.read(cx).state.dialog, Some(Dialog::Invite)));
        window.input("desktop.example:47070", cx);
        window.click("invite-generate", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Invite(address)) if address == "desktop.example:47070"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn invite_entry_explains_setup_and_creator_requirements(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("invite", cx);
        assert!(matches!(view.read(cx).state.dialog, Some(Dialog::Invite)));
        assert!(window.try_find("invite-generate").is_none());
        window.click("dialog-cancel", cx);

        let mut farm = snapshot(true);
        farm.can_invite = false;
        replies.send(Ok(Reply::Snapshot(farm))).unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        window.click("tab-1", cx);
        window.click("invite", cx);
        assert!(matches!(view.read(cx).state.dialog, Some(Dialog::Invite)));
        assert!(window.try_find("invite-generate").is_none());
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

fn near(a: gpui_kit::Pixels, b: gpui_kit::Pixels) {
    assert!((a - b).abs() <= px(1.), "layout mismatch: {a:?} vs {b:?}");
}

#[gpui_kit::test]
fn build_version_stays_in_bottom_left_on_every_tab(cx: &mut TestAppContext) {
    let (handle, _, requests, _) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let version_id = concat!(
            "build-version-v",
            env!("CARGO_PKG_VERSION"),
            "-",
            env!("CRABFARM_BUILD_CHANNEL")
        );
        let initial = window.find(version_id).bounds();
        for i in 0..Tab::ALL.len() {
            window.click(format!("tab-{i}"), cx);
            let version = window.find(version_id);
            assert!(version.visible());
            assert_eq!(version.bounds(), initial);
            near(version.bounds().left(), px(12.));
            assert!(version.bounds().top() >= window.find("sidebar").bounds().bottom());
            assert!(version.bounds().bottom() <= px(520.));
            assert!(version.bounds().bottom() >= px(500.));
        }
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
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
        for i in 0..Tab::ALL.len() {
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
    let (handle, view, requests, _) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.snapshot.as_mut().unwrap().autostart = Some(true);
            cx.notify();
        });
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
fn startup_shows_only_current_action_and_requires_confirmation(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 900., 1000.);
    for autostart in [false, true] {
        let mut farm = snapshot(true);
        farm.autostart = Some(autostart);
        replies.send(Ok(Reply::Snapshot(farm))).unwrap();
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
            window.render_frame(cx);
            window.click("tab-5", cx);
            let (shown, hidden) = if autostart {
                ("startup-disable", "startup-enable")
            } else {
                ("startup-enable", "startup-disable")
            };
            assert!(window.try_find(hidden).is_none());
            assert_ne!(window.find(shown).disabled(), Some(true));
            // Settings is scrollable; the additional scheduling mode can put
            // startup controls below the viewport at this window size.
            window.scroll(
                "page-scroll",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-1200.))),
                cx,
            );
            window.render_frame(cx);
            window.click(shown, cx);
            assert!(requests.try_recv().is_err(), "startup needs confirmation");
            window.render_frame(cx);
            window.click("confirm", cx);
            assert!(
                matches!(requests.try_recv(), Ok(Request::Startup(enabled)) if enabled != autostart)
            );
            window.render_frame(cx);
            assert_eq!(window.find(shown).disabled(), Some(true));
            replies
                .send(Ok(Reply::Done("Startup configuration updated.")))
                .unwrap();
            view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
            assert!(matches!(requests.try_recv(), Ok(Request::Snapshot)));
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn configured_farm_without_startup_support_shows_start_but_hides_startup(cx: &mut TestAppContext) {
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
        assert!(window.try_find("startup-enable").is_none());
        assert!(window.try_find("startup-disable").is_none());
        assert!(requests.try_recv().is_err());
        window.click("tab-2", cx);
        window.click("diagnose", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Diagnostics)));
        assert_eq!(window.find("diagnose").disabled(), Some(true));
        replies.send(Err(Failure::Operation)).unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert!(!view.read(cx).state.busy);
        assert!(window.try_find("setup").is_none());
        assert!(window.find("start").visible());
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
                let button = window.find(format!("tab-{index}"));
                assert!(
                    button.visible(),
                    "tab {index} not reachable at {width}x{height}"
                );
                assert!(button.bounds().bottom() <= px(height));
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
fn disconnected_worker_keeps_setup_open_for_retry(cx: &mut TestAppContext) {
    let (handle, view, requests, _replies) = fixture(cx, 1080., 760.);
    drop(requests);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("setup", cx);
        window.click("setup-submit", cx);
        assert!(matches!(view.read(cx).state.dialog, Some(Dialog::Setup)));
        assert!(view.read(cx).join_code.is_some());
        assert!(!view.read(cx).state.busy);
        assert!(!view.read(cx).state.message.is_empty());
    })
    .unwrap();
}

#[gpui_kit::test]
fn existing_farm_has_an_explicit_join_entry(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 640., 520.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.snapshot = Some(snapshot(true));
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("join-farm").is_none());
        assert!(window.try_find("refresh").is_none());
        window.click("tab-1", cx);
        assert!(view.read(cx).state.tab == Tab::Machines);
        assert!(window.find("join-farm").visible());
        window.click("join-farm", cx);
        assert!(
            requests.try_recv().is_err(),
            "opening join must not leave a farm"
        );
        window.render_frame(cx);
        assert!(window.find("dialog-cancel").visible());
        window.click("dialog-cancel", cx);
        assert!(view.read(cx).join_code.is_none());
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn joining_requires_code_stopped_node_and_confirmation(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 1080., 760.);
    let code = crabfarm::farm::JoinCode {
        token: [7; 16],
        cert_fp: [8; 16],
        addr: "127.0.0.1:12345".into(),
    }
    .encode();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.snapshot = Some(snapshot(true));
            dashboard.state.snapshot.as_mut().unwrap().running = true;
            cx.notify();
        });
        window.render_frame(cx);
        window.click("tab-1", cx);
        window.click("join-farm", cx);
        view.update(cx, |dashboard, cx| {
            assert!(!dashboard.submit_dialog(window, cx));
            dashboard.state.snapshot.as_mut().unwrap().running = false;
            dashboard
                .name
                .update(cx, |input, cx| input.set_value("fixture", window, cx));
            assert!(
                !dashboard.submit_dialog(window, cx),
                "empty code cannot leave a farm"
            );
            dashboard
                .join_code
                .as_ref()
                .unwrap()
                .update(cx, |input, cx| input.set_value(&code, window, cx));
            assert!(dashboard.submit_dialog(window, cx));
            assert!(matches!(
                dashboard.state.dialog,
                Some(Dialog::JoinFarmConfirm)
            ));
            dashboard.state.snapshot.as_mut().unwrap().running = true;
            assert!(!dashboard.submit_dialog(window, cx));
            dashboard.state.snapshot.as_mut().unwrap().running = false;
        });
        assert!(requests.try_recv().is_err());
        window.render_frame(cx);
        window.click("join-confirm", cx);
        assert!(
            matches!(requests.try_recv(), Ok(Request::JoinFarm { name, code: submitted })
            if name == "fixture" && *submitted == code)
        );
        assert!(view.read(cx).join_code.is_none());
        assert!(view.read(cx).state.dialog.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn invitation_reply_from_cancelled_dialog_is_not_shown_in_reopened_dialog(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| {
            dashboard.state.snapshot = Some(snapshot(true));
            dashboard.open_dialog(Dialog::Invite, window, cx)
        });
        window.render_frame(cx);
        window.click("invite-generate", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Invite(_))));
        window.click("dialog-cancel", cx);
        // Programmatic reopen before the old request completes must not reuse its reply.
        view.update(cx, |dashboard, cx| {
            dashboard.open_dialog(Dialog::Invite, window, cx);
        });
        replies
            .send(Ok(Reply::Invite(
                "cancelled-fixture-code".to_string().into(),
            )))
            .unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert!(view.read(cx).state.invite.is_empty());
        assert!(window.try_find("invite-copy").is_none());
        window.click("invite-generate", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Invite(_))));
        replies
            .send(Ok(Reply::Invite("current-fixture-code".to_string().into())))
            .unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert_eq!(&*view.read(cx).state.invite, "current-fixture-code");
        assert!(window.find("invite-copy").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn cancelling_setup_destroys_password_editor_before_reopening(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("setup", cx);
        window.click("join-code", cx);
        window.input("discarded-fixture-code", cx);
        window.click("dialog-cancel", cx);
        assert!(view.read(cx).join_code.is_none());
        assert!(view.read(cx).state.dialog.is_none());
        window.click("setup", cx);
        assert_eq!(window.find("machine-name").focused(), Some(true));
        let input = view.read(cx).join_code.as_ref().unwrap();
        assert!(input.read(cx).value().is_empty());
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn confirmations_route_only_after_submit_and_never_while_busy(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        for confirmation in [
            Confirmation::Stop,
            Confirmation::Startup(true),
            Confirmation::Startup(false),
        ] {
            view.update(cx, |dashboard, cx| {
                dashboard.act(Action::Confirm(confirmation), window, cx);
            });
            window.render_frame(cx);
            assert!(requests.try_recv().is_err());
            window.click("dialog-cancel", cx);
            assert!(requests.try_recv().is_err());
            view.update(cx, |dashboard, cx| {
                dashboard.act(Action::Confirm(confirmation), window, cx);
                dashboard.state.busy = true;
                dashboard.act(Action::Submit, window, cx);
            });
            window.render_frame(cx);
            assert_eq!(window.find("confirm").disabled(), Some(true));
            assert!(view.read(cx).state.dialog.is_some());
            assert!(requests.try_recv().is_err());
            replies.send(Err(Failure::Operation)).unwrap();
            view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
            window.render_frame(cx);
            window.click("confirm", cx);
            match (confirmation, requests.try_recv().unwrap()) {
                (Confirmation::Stop, Request::Stop)
                | (Confirmation::Startup(true), Request::Startup(true))
                | (Confirmation::Startup(false), Request::Startup(false)) => {}
                _ => panic!("confirmation routed to wrong backend request"),
            }
            assert!(view.read(cx).state.dialog.is_none());
            replies.send(Err(Failure::Operation)).unwrap();
            view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn cache_refresh_disables_cache_actions_until_reply(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("tab-4", cx);
        window.click("cache-refresh", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Cache)));
        assert_eq!(window.find("cache-refresh").disabled(), Some(true));
        assert_eq!(window.find("cache-clear").disabled(), Some(true));
        window.click("cache-clear", cx);
        assert!(view.read(cx).state.dialog.is_none());

        replies.send(Err(Failure::Operation)).unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert_ne!(window.find("cache-refresh").disabled(), Some(true));
        window.click("cache-clear", cx);
        assert!(matches!(
            view.read(cx).state.dialog,
            Some(Dialog::Confirm(Confirmation::ClearCache))
        ));
        assert!(requests.try_recv().is_err());
    })
    .unwrap();
}

#[gpui_kit::test]
fn invite_dialog_discards_codes_after_cancel(cx: &mut TestAppContext) {
    let (handle, view, requests, replies) = fixture(cx, 1080., 760.);
    let mut farm = snapshot(true);
    farm.running = true;
    replies.send(Ok(Reply::Snapshot(farm))).unwrap();
    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        window.click("tab-4", cx);
        assert!(window.try_find("invite").is_none());
        window.click("tab-1", cx);
        window.click("invite", cx);
        assert_eq!(window.find("invite-address").focused(), Some(true));
        window.input("desktop.example:47070", cx);
        window.click("invite-generate", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Invite(address)) if address == "desktop.example:47070"));

        replies.send(Ok(Reply::Invite("fixture-code".to_string().into()))).unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert!(!view.read(cx).state.reveal);
        window.click("invite-reveal", cx);
        assert!(view.read(cx).state.reveal);
        window.click("dialog-cancel", cx);
        assert!(view.read(cx).state.invite.is_empty());

        window.click("invite", cx);
        assert!(window.try_find("invite-reveal").is_none());
        assert!(window.try_find("invite-copy").is_none());
        window.click("invite-generate", cx);
        assert!(matches!(requests.try_recv(), Ok(Request::Invite(_))));
        window.click("dialog-cancel", cx);
        replies.send(Ok(Reply::Invite("late-fixture-code".to_string().into()))).unwrap();
        view.update(cx, |dashboard, cx| dashboard.tick(window, cx));
        window.render_frame(cx);
        assert!(view.read(cx).state.invite.is_empty());
        assert!(!view.read(cx).state.reveal);
    })
    .unwrap();
}

#[gpui_kit::test]
fn confirmation_is_centered_and_blocks_background_actions(cx: &mut TestAppContext) {
    let (handle, view, requests, _) = fixture(cx, 1080., 760.);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("tab-4", cx);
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
