use super::*;
use ksni::Tray as _;

fn fixture() -> (LinuxTray, Receiver<TrayAction>) {
    let (requested, actions) = mpsc::channel();
    (
        LinuxTray {
            requested,
            ready: Default::default(),
            available: Default::default(),
        },
        actions,
    )
}

#[test]
fn activation_and_every_menu_item_wake_the_ui_without_a_display() {
    let (mut tray, actions) = fixture();
    tray.activate(0, 0);
    assert!(matches!(actions.try_recv(), Ok(TrayAction::Open)));
    assert!(tray.ready.swap(false, Ordering::AcqRel));
    let menu = tray.menu();
    assert_eq!(menu.len(), Tab::ALL.len() + 6);
    let mut labels = Vec::new();
    for item in menu {
        if let ksni::MenuItem::Standard(item) = item {
            labels.push(item.label);
            (item.activate)(&mut tray);
            assert!(tray.ready.swap(false, Ordering::AcqRel));
        }
    }
    assert_eq!(
        labels,
        [
            "Open crabfarm",
            "Overview",
            "Machines",
            "Activity",
            "Settings",
            "Refresh status",
            "Quit app (keep node running)"
        ]
    );
    assert!(matches!(actions.try_recv(), Ok(TrayAction::Open)));
    for tab in Tab::ALL {
        assert!(matches!(actions.try_recv(), Ok(TrayAction::Page(page)) if page == tab));
    }
    assert!(matches!(actions.try_recv(), Ok(TrayAction::Refresh)));
    assert!(matches!(actions.try_recv(), Ok(TrayAction::Quit)));
    assert!(actions.try_recv().is_err());
}

#[test]
fn host_loss_disables_hiding_and_wakes_the_hidden_window() {
    let (tray, actions) = fixture();
    tray.watcher_online();
    assert!(tray.available.load(Ordering::Acquire));
    assert!(matches!(
        actions.try_recv(),
        Ok(TrayAction::Availability(true))
    ));
    assert!(tray.watcher_offline(ksni::OfflineReason::No));
    assert!(!tray.available.load(Ordering::Acquire));
    assert!(tray.ready.load(Ordering::Acquire));
    assert!(matches!(
        actions.try_recv(),
        Ok(TrayAction::Availability(false))
    ));
}

#[test]
fn status_notifier_icon_preserves_rgba_alpha_in_network_argb_order() {
    let (tray, _) = fixture();
    let icons = tray.icon_pixmap();
    assert_eq!((icons[0].width, icons[0].height), (32, 32));
    let source = include_bytes!("../../../icons/tray.rgba");
    assert_eq!(icons[0].data.len(), source.len());
    for (argb, rgba) in icons[0]
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .zip(source.as_chunks::<4>().0)
    {
        assert_eq!(*argb, [rgba[3], rgba[0], rgba[1], rgba[2]]);
    }
}

#[test]
fn service_termination_disables_hiding_and_wakes_the_ui() {
    let (tray, actions) = fixture();
    let available = tray.available.clone();
    let ready = tray.ready.clone();
    tray.watcher_online();
    let _ = actions.try_recv();
    ready.store(false, Ordering::Release);
    drop(tray);
    assert!(!available.load(Ordering::Acquire));
    assert!(ready.load(Ordering::Acquire));
    assert!(matches!(
        actions.try_recv(),
        Ok(TrayAction::Availability(false))
    ));
}
