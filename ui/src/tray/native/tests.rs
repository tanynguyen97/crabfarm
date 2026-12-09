use super::*;
use tray_icon::{MouseButton, MouseButtonState, Rect, TrayIconEvent, TrayIconId};

#[test]
#[cfg(windows)] // AppKit menu construction requires the main event thread.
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
