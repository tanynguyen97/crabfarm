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
    Projects,
    Settings,
}

impl Tab {
    pub const ALL: [Self; 6] = [
        Self::Overview,
        Self::Machines,
        Self::Projects,
        Self::Activity,
        Self::Cache,
        Self::Settings,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Machines => "Machines",
            Self::Activity => "Activity",
            Self::Cache => "Cache",
            Self::Projects => "Cargo routing",
            Self::Settings => "Settings",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccentChoice {
    #[default]
    Orange,
    Blue,
    Teal,
    Violet,
}

impl AccentChoice {
    pub const ALL: [Self; 4] = [Self::Orange, Self::Blue, Self::Teal, Self::Violet];

    pub fn label(self) -> &'static str {
        match self {
            Self::Orange => "Orange",
            Self::Blue => "Blue",
            Self::Teal => "Teal",
            Self::Violet => "Violet",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub accent: AccentChoice,
    pub minimize_to_tray: bool,
}

/// A tray is optional; explicit Quit must never be intercepted as hide-to-tray.
pub fn hide_to_tray(tray_available: bool, quitting: bool) -> bool {
    tray_available && !quitting
}

#[cfg(test)]
mod tests;
