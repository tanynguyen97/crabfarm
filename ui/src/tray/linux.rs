//! StatusNotifier tray for Linux desktops, without a second GUI event loop.
use super::{OPEN_LABEL, TrayAction, quit_label, status_label};
use crate::model::Tab;
use std::sync::mpsc::{self, Receiver};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
};

struct LinuxTray {
    requested: Sender<TrayAction>,
    ready: Arc<AtomicBool>,
    available: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

impl LinuxTray {
    fn notify(&self, action: TrayAction) {
        let _ = self.requested.send(action);
        self.ready.store(true, Ordering::Release);
    }

    fn item(label: &str, action: TrayAction) -> ksni::MenuItem<Self> {
        ksni::menu::StandardItem {
            label: label.into(),
            activate: Box::new(move |tray: &mut Self| tray.notify(action)),
            ..Default::default()
        }
        .into()
    }

    fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::Release);
        self.notify(TrayAction::Availability(available));
    }
}

impl ksni::Tray for LinuxTray {
    fn id(&self) -> String {
        "dev.tanynguyen97.crabfarm".into()
    }

    fn title(&self) -> String {
        std::env::var("CRABFARM_UI_INSTANCE")
            .map(|label| format!("crabfarm — {label}"))
            .unwrap_or_else(|_| "crabfarm".into())
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.title(),
            ..Default::default()
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let mut data = include_bytes!("../../icons/tray.rgba").to_vec();
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.rotate_right(1);
        }
        vec![ksni::Icon {
            width: 32,
            height: 32,
            data,
        }]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.notify(TrayAction::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let running = self.running.load(Ordering::Acquire);
        let mut menu = vec![
            Self::item(OPEN_LABEL, TrayAction::Open),
            ksni::MenuItem::Separator,
        ];
        menu.extend(
            Tab::ALL
                .into_iter()
                .map(|tab| Self::item(tab.title(), TrayAction::Page(tab))),
        );
        menu.extend([
            ksni::MenuItem::Separator,
            ksni::menu::StandardItem {
                label: status_label(running).into(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            Self::item("Refresh status", TrayAction::Refresh),
            ksni::MenuItem::Separator,
            Self::item(quit_label(running), TrayAction::Quit),
        ]);
        menu
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        self.set_available(false);
        true
    }

    fn watcher_online(&self) {
        self.set_available(true);
    }
}

impl Drop for LinuxTray {
    fn drop(&mut self) {
        // Unexpected service termination must never strand a hidden window.
        self.set_available(false);
    }
}

// Clones in iced messages share one service owner. Only the last drop shuts down.
struct Service(ksni::Handle<LinuxTray>);
impl Drop for Service {
    fn drop(&mut self) {
        drop(self.0.shutdown());
    }
}

#[derive(Clone)]
pub struct Tray {
    service: Arc<Service>,
    actions: Arc<std::sync::Mutex<Receiver<TrayAction>>>,
    ready: Arc<AtomicBool>,
    available: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

impl Tray {
    pub async fn new(ready: Arc<AtomicBool>, running: bool) -> Option<Self> {
        let (requested, actions) = mpsc::channel();
        let available = Arc::new(AtomicBool::new(true));
        let running = Arc::new(AtomicBool::new(running));
        let tray = LinuxTray {
            requested,
            ready: ready.clone(),
            available: available.clone(),
            running: running.clone(),
        };
        let handle = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            ksni::TrayMethods::spawn(tray),
        )
        .await
        .ok()?
        .ok()?;
        Some(Self {
            service: Arc::new(Service(handle)),
            actions: Arc::new(std::sync::Mutex::new(actions)),
            ready,
            available,
            running,
        })
    }

    pub fn set_running(&self, running: bool) -> iced::Task<()> {
        if self.running.swap(running, Ordering::AcqRel) == running {
            return iced::Task::none();
        }
        let service = self.service.clone();
        iced::Task::future(async move {
            // Menu generation reads the latest value even if refresh tasks overlap.
            let _ = service.0.update(|_| ()).await;
        })
    }

    pub fn available(&self) -> bool {
        self.available.load(Ordering::Acquire) && !self.service.0.is_closed()
    }

    pub fn take_action(&self) -> Option<TrayAction> {
        self.ready.store(false, Ordering::Release);
        self.actions.lock().ok()?.try_recv().ok()
    }
}

#[cfg(test)]
mod tests;
