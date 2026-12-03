#![cfg_attr(windows, windows_subsystem = "windows")]
mod activity;
mod assets;
mod backend;
#[cfg(test)]
mod build_channel;
mod dashboard;
#[cfg(windows)]
mod minimize_to_tray;
mod model;
mod state;
#[cfg(windows)]
mod tray;
mod worker;

use dashboard::Dashboard;
use gpui_kit::{component::Theme, *};

fn main() {
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1080.), px(760.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(640.), px(520.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(
                            std::env::var("CRABFARM_UI_INSTANCE")
                                .map(|label| format!("crabfarm — {label}"))
                                .unwrap_or_else(|_| "crabfarm".into())
                                .into(),
                        ),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    Theme::sync_system_appearance(Some(window), cx);
                    cx.new(|cx| Dashboard::new(window, cx))
                },
            )
            .expect("open crabfarm window");
        });
}
