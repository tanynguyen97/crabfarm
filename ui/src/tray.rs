//! Windows-only tray and window adapter. Called exclusively on GPUI's UI thread.
use crate::model::Tab;
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver},
};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconEvent,
    menu::{Menu, MenuId, MenuItem, PredefinedMenuItem},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_RESTORE, ShowWindow};

#[derive(Clone, Copy)]
pub enum TrayAction {
    Open,
    Page(Tab),
    Refresh,
    Quit,
}

fn click_action(event: &TrayIconEvent) -> Option<TrayAction> {
    match event {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } => Some(TrayAction::Open),
        _ => None,
    }
}

fn create_menu() -> Result<(Menu, Vec<(MenuId, TrayAction)>), tray_icon::menu::Error> {
    let menu = Menu::new();
    let mut actions = Vec::new();
    let mut append = |label: &str, action| {
        let item = MenuItem::new(label, true, None);
        menu.append(&item)?;
        actions.push((item.id().clone(), action));
        Ok::<_, tray_icon::menu::Error>(())
    };
    append("Open crabfarm", TrayAction::Open)?;
    menu.append(&PredefinedMenuItem::separator())?;
    for tab in Tab::ALL {
        append(tab.title(), TrayAction::Page(tab))?;
    }
    menu.append(&PredefinedMenuItem::separator())?;
    append("Refresh status", TrayAction::Refresh)?;
    menu.append(&PredefinedMenuItem::separator())?;
    append("Quit app (keep node running)", TrayAction::Quit)?;
    Ok((menu, actions))
}

pub struct Tray {
    _icon: TrayIcon,
    actions: Receiver<TrayAction>,
}

impl Tray {
    pub fn new(window: &mut Window, cx: &mut gpui_kit::App) -> Option<Self> {
        let (menu, menu_actions) = create_menu().ok()?;
        let icon =
            tray_icon::Icon::from_rgba(include_bytes!("../icons/tray.rgba").to_vec(), 32, 32)
                .ok()?;
        let icon = tray_icon::TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip(
                std::env::var("CRABFARM_UI_INSTANCE")
                    .map(|label| format!("crabfarm — {label}"))
                    .unwrap_or_else(|_| "crabfarm".into()),
            )
            .with_icon(icon)
            .build()
            .ok()?;
        let (requested, actions) = mpsc::channel();
        let quit_requested = Arc::new(AtomicBool::new(false));
        let quitting = quit_requested.clone();
        let menu_requested = requested.clone();
        tray_icon::menu::MenuEvent::set_event_handler(Some(
            move |event: tray_icon::menu::MenuEvent| {
                if let Some((_, action)) = menu_actions.iter().find(|(id, _)| *id == event.id) {
                    if matches!(action, TrayAction::Quit) {
                        quitting.store(true, Ordering::Relaxed);
                    }
                    let _ = menu_requested.send(*action);
                }
            },
        ));
        let icon_id = icon.id().clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if event.id() == &icon_id
                && let Some(action) = click_action(&event)
            {
                let _ = requested.send(action);
            }
        }));
        crate::minimize_to_tray::install(window);
        window.on_window_should_close(cx, move |window, _| {
            if crate::model::hide_to_tray(true, quit_requested.load(Ordering::Relaxed)) {
                hide(window);
                false
            } else {
                true
            }
        });
        Some(Self {
            _icon: icon,
            actions,
        })
    }

    pub fn take_action(&self) -> Option<TrayAction> {
        self.actions.try_recv().ok()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        tray_icon::menu::MenuEvent::set_event_handler(None::<fn(tray_icon::menu::MenuEvent)>);
        TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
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

#[cfg(test)]
mod tests {
    use super::*;
    use tray_icon::{MouseButton, MouseButtonState, Rect, TrayIconEvent, TrayIconId};

    #[test]
    fn menu_contains_open_every_page_refresh_and_quit() {
        let (menu, actions) = create_menu().unwrap();
        assert_eq!(menu.items().len(), Tab::ALL.len() + 6);
        assert_eq!(actions.len(), Tab::ALL.len() + 3);
        assert!(matches!(actions[0].1, TrayAction::Open));
        for (index, tab) in Tab::ALL.into_iter().enumerate() {
            assert!(matches!(actions[index + 1].1, TrayAction::Page(page) if page == tab));
        }
        assert!(matches!(actions[Tab::ALL.len() + 1].1, TrayAction::Refresh));
        assert!(matches!(actions[Tab::ALL.len() + 2].1, TrayAction::Quit));
    }

    #[test]
    fn only_left_button_release_opens_the_ui() {
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            for button_state in [MouseButtonState::Down, MouseButtonState::Up] {
                let event = TrayIconEvent::Click {
                    id: TrayIconId::new("test"),
                    position: Default::default(),
                    rect: Rect::default(),
                    button,
                    button_state,
                };
                assert_eq!(
                    matches!(click_action(&event), Some(TrayAction::Open)),
                    button == MouseButton::Left && button_state == MouseButtonState::Up,
                );
            }
        }
        assert!(
            click_action(&TrayIconEvent::Move {
                id: TrayIconId::new("test"),
                position: Default::default(),
                rect: Rect::default(),
            })
            .is_none()
        );
    }
}
