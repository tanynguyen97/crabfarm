//! Windows/macOS tray, created and drained on iced's event thread.
use super::{OPEN_LABEL, TrayAction, quit_label, status_label};
use crate::model::Tab;
use std::sync::mpsc::{self, Receiver};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconEvent,
    menu::{Menu, MenuId, MenuItem, PredefinedMenuItem},
};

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

struct TrayMenu {
    menu: Menu,
    actions: Vec<(MenuId, TrayAction)>,
    status: MenuItem,
    quit: MenuItem,
    running: bool,
}

impl TrayMenu {
    fn set_running(&mut self, running: bool) {
        if self.running != running {
            self.status.set_text(status_label(running));
            self.quit.set_text(quit_label(running));
            self.running = running;
        }
    }
}

fn create_menu(running: bool) -> Result<TrayMenu, tray_icon::menu::Error> {
    let menu = Menu::new();
    let mut actions = Vec::new();
    let mut append = |label: &str, action| {
        let item = MenuItem::new(label, true, None);
        menu.append(&item)?;
        actions.push((item.id().clone(), action));
        Ok::<_, tray_icon::menu::Error>(item)
    };
    append(OPEN_LABEL, TrayAction::Open)?;
    menu.append(&PredefinedMenuItem::separator())?;
    for tab in Tab::ALL {
        append(tab.title(), TrayAction::Page(tab))?;
    }
    menu.append(&PredefinedMenuItem::separator())?;
    let status = MenuItem::new(status_label(running), false, None);
    menu.append(&status)?;
    append("Refresh status", TrayAction::Refresh)?;
    menu.append(&PredefinedMenuItem::separator())?;
    let quit = append(quit_label(running), TrayAction::Quit)?;
    #[cfg(windows)]
    {
        use tray_icon::menu::ContextMenu;
        use windows_sys::Win32::UI::WindowsAndMessaging::SetMenuDefaultItem;

        // SAFETY: `menu` owns this popup handle on the UI thread. Open is at position 0.
        unsafe { SetMenuDefaultItem(menu.hpopupmenu() as _, 0, 1) };
    }
    Ok(TrayMenu {
        menu,
        actions,
        status,
        quit,
        running,
    })
}

pub struct Tray {
    _icon: TrayIcon,
    menu: TrayMenu,
    actions: Receiver<TrayAction>,
    ready: Arc<AtomicBool>,
}

impl Tray {
    pub fn new(ready: Arc<AtomicBool>, running: bool) -> Option<Self> {
        let mut menu = create_menu(running).ok()?;
        let icon =
            tray_icon::Icon::from_rgba(include_bytes!("../../icons/tray.rgba").to_vec(), 32, 32)
                .ok()?;
        let icon = tray_icon::TrayIconBuilder::new()
            .with_menu(Box::new(menu.menu.clone()))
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
        let menu_actions = std::mem::take(&mut menu.actions);
        let menu_requested = requested.clone();
        let menu_ready = ready.clone();
        tray_icon::menu::MenuEvent::set_event_handler(Some(
            move |event: tray_icon::menu::MenuEvent| {
                if let Some((_, action)) = menu_actions.iter().find(|(id, _)| *id == event.id) {
                    let _ = menu_requested.send(*action);
                    menu_ready.store(true, Ordering::Release);
                }
            },
        ));
        let icon_id = icon.id().clone();
        let icon_ready = ready.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if event.id() == &icon_id
                && let Some(action) = click_action(&event)
            {
                let _ = requested.send(action);
                icon_ready.store(true, Ordering::Release);
            }
        }));
        Some(Self {
            _icon: icon,
            menu,
            actions,
            ready,
        })
    }

    pub fn set_running(&mut self, running: bool) {
        self.menu.set_running(running);
    }

    pub fn available(&self) -> bool {
        true
    }

    pub fn take_action(&self) -> Option<TrayAction> {
        self.ready.store(false, Ordering::Release);
        self.actions.try_recv().ok()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        tray_icon::menu::MenuEvent::set_event_handler(None::<fn(tray_icon::menu::MenuEvent)>);
        TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
    }
}

#[cfg(test)]
mod tests;
