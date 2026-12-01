//! UI policy independent of rendering and I/O.
#[derive(Clone, Copy, Default)]
pub struct Peer {
    pub online: bool,
    pub accepting: bool,
    pub compatible: bool,
    pub failing: bool,
    pub total: u32,
    pub busy: u32,
}

#[derive(Default, Debug, PartialEq)]
pub struct Overview {
    pub connected: usize,
    pub slots: u32,
    pub ready: bool,
    pub attention: bool,
}

pub fn overview(peers: &[Peer], live: bool) -> Overview {
    if !live {
        return Overview::default();
    }
    let mut result = Overview::default();
    for peer in peers.iter().filter(|p| p.online) {
        result.connected += 1;
        result.attention |= peer.failing;
        if peer.accepting && peer.compatible && !peer.failing {
            result.ready = true;
            result.slots = result
                .slots
                .saturating_add(peer.total.saturating_sub(peer.busy));
        }
    }
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Machines,
    Activity,
    Cache,
    Diagnostics,
    Projects,
    Settings,
}

impl Tab {
    pub const ALL: [Self; 7] = [
        Self::Overview,
        Self::Machines,
        Self::Activity,
        Self::Cache,
        Self::Diagnostics,
        Self::Settings,
        Self::Projects,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Machines => "Machines",
            Self::Activity => "Activity",
            Self::Cache => "Cache",
            Self::Diagnostics => "Diagnostics",
            Self::Projects => "Cargo routing",
            Self::Settings => "Settings",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

/// A tray is optional; explicit Quit must never be intercepted as hide-to-tray.
pub fn hide_to_tray(tray_available: bool, quitting: bool) -> bool {
    tray_available && !quitting
}

#[cfg(test)]
mod tests {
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
            compatible: true,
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
                compatible: false,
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
            compatible: true,
            total: 2,
            busy: 9,
            failing: false,
        };
        assert_eq!(overview(&[peer], true).slots, 0);
    }
}
