//! Windows-only tray and window adapter. Called exclusively on GPUI's UI thread.
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use tray_icon::{
    TrayIcon,
    menu::{Menu, MenuItem},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_RESTORE, ShowWindow};

#[derive(Clone, Copy)]
pub enum TrayAction {
    Open,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    action: Arc<AtomicU8>,
}

impl Tray {
    pub fn new(window: &mut Window, cx: &mut gpui_kit::App) -> Option<Self> {
        let open = MenuItem::new("Open crabfarm", true, None);
        let quit = MenuItem::new("Quit app (keep node running)", true, None);
        let menu = Menu::new();
        menu.append(&open).ok()?;
        menu.append(&quit).ok()?;
        let icon =
            tray_icon::Icon::from_rgba(include_bytes!("../icons/tray.rgba").to_vec(), 32, 32)
                .ok()?;
        let icon = tray_icon::TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("crabfarm")
            .with_icon(icon)
            .build()
            .ok()?;
        let action = Arc::new(AtomicU8::new(0));
        let requested = action.clone();
        let open_id = open.id().clone();
        let quit_id = quit.id().clone();
        tray_icon::menu::MenuEvent::set_event_handler(Some(
            move |event: tray_icon::menu::MenuEvent| {
                if event.id == open_id {
                    requested.store(1, Ordering::Relaxed);
                } else if event.id == quit_id {
                    requested.store(2, Ordering::Relaxed);
                }
            },
        ));
        crate::minimize_to_tray::install(window);
        let quit_requested = action.clone();
        window.on_window_should_close(cx, move |window, _| {
            if crate::model::hide_to_tray(true, quit_requested.load(Ordering::Relaxed) == 2) {
                hide(window);
                false
            } else {
                true
            }
        });
        Some(Self {
            _icon: icon,
            action,
        })
    }

    pub fn take_action(&self) -> Option<TrayAction> {
        match self.action.swap(0, Ordering::Relaxed) {
            1 => Some(TrayAction::Open),
            2 => Some(TrayAction::Quit),
            _ => None,
        }
    }
}

pub fn hide(window: &Window) {
    if let Some(hwnd) = hwnd(window) {
        // SAFETY: the window's live HWND is used synchronously on its owning thread.
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn restore(window: &mut Window) {
    if let Some(hwnd) = hwnd(window) {
        // SAFETY: the window's live HWND is used synchronously on its owning thread.
        unsafe {
            ShowWindow(hwnd, SW_RESTORE);
        }
    }
    window.activate_window();
}

fn hwnd(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as _),
        _ => None,
    }
}
