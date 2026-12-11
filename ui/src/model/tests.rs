use super::*;

#[test]
fn theme_selection_follows_system_only_when_requested() {
    assert!(ThemeChoice::System.is_dark(true));
    assert!(!ThemeChoice::System.is_dark(false));
    assert!(!ThemeChoice::Light.is_dark(true));
    assert!(ThemeChoice::Dark.is_dark(false));
}

#[test]
fn close_and_minimize_hide_only_with_a_tray_and_never_on_quit() {
    assert!(hide_to_tray(true, false));
    assert!(!hide_to_tray(false, false));
    assert!(!hide_to_tray(true, true));
    assert!(!hide_to_tray(false, true));
}

#[test]
fn stale_and_unusable_capacity_is_not_presented_as_ready() {
    let base = Peer {
        online: true,
        accepting: true,
        diagnostic_host_supported: true,
        counted_in_capacity_estimate: true,
        total: 8,
        busy: 2,
        failing: false,
    };
    let peers = [
        base,
        Peer {
            online: false,
            ..base
        },
        Peer {
            accepting: false,
            ..base
        },
        Peer {
            counted_in_capacity_estimate: false,
            ..base
        },
        Peer {
            failing: true,
            ..base
        },
    ];
    assert_eq!(
        overview(&peers, true),
        Overview {
            connected: 4,
            slots: 6,
            ready: true,
            attention: true
        }
    );
    assert_eq!(overview(&peers, false), Overview::default());
}

#[test]
fn empty_and_overcommitted_farms_are_safe() {
    assert!(!overview(&[], true).ready);
    let peer = Peer {
        online: true,
        accepting: true,
        diagnostic_host_supported: true,
        counted_in_capacity_estimate: true,
        total: 2,
        busy: 9,
        failing: false,
    };
    assert_eq!(overview(&[peer], true).slots, 0);
}

#[test]
fn main_navigation_places_repositories_after_machines() {
    assert_eq!(
        Tab::ALL.into_iter().map(Tab::title).collect::<Vec<_>>(),
        vec![
            "Overview",
            "Machines",
            "Repositories",
            "Activity",
            "Settings"
        ]
    );
}
