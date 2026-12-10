use super::*;
use tray_icon::{MouseButton, MouseButtonState, Rect, TrayIconEvent, TrayIconId};

#[test]
#[cfg(windows)] // AppKit menu construction requires the main event thread.
fn menu_contains_open_every_page_refresh_and_quit() {
    let mut tray_menu = create_menu(false).unwrap();
    let menu = &tray_menu.menu;
    let actions = &tray_menu.actions;
    assert_eq!(menu.items().len(), Tab::ALL.len() + 7);
    assert_eq!(
        menu.items()[0].as_menuitem().unwrap().text(),
        "Open Crabfarm UI"
    );
    assert_eq!(actions.len(), Tab::ALL.len() + 3);
    assert!(matches!(actions[0].1, TrayAction::Open));
    for (index, tab) in Tab::ALL.into_iter().enumerate() {
        assert!(matches!(actions[index + 1].1, TrayAction::Page(page) if page == tab));
    }
    assert!(matches!(actions[Tab::ALL.len() + 1].1, TrayAction::Refresh));
    assert!(matches!(actions[Tab::ALL.len() + 2].1, TrayAction::Quit));
    let status = menu.items()[Tab::ALL.len() + 3]
        .as_menuitem()
        .unwrap()
        .clone();
    let quit = menu.items().last().unwrap().as_menuitem().unwrap().clone();
    assert!(!status.is_enabled());
    for running in [false, true, true, false] {
        tray_menu.set_running(running);
        assert_eq!(
            status.text(),
            if running {
                "Status: Running"
            } else {
                "Status: Stopped"
            }
        );
        assert_eq!(
            quit.text(),
            if running {
                "Quit app (keep node running)"
            } else {
                "Quit app (node stopped)"
            }
        );
    }
    use tray_icon::menu::ContextMenu;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetMenuDefaultItem;
    // SAFETY: The popup handle is owned by this test's live menu on the same thread.
    assert_eq!(
        unsafe { GetMenuDefaultItem(tray_menu.menu.hpopupmenu() as _, 1, 0) },
        0
    );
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
