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
    Settings,
}

impl Tab {
    pub const ALL: [Self; 6] = [
        Self::Overview,
        Self::Machines,
        Self::Activity,
        Self::Cache,
        Self::Diagnostics,
        Self::Settings,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Machines => "Machines",
            Self::Activity => "Activity",
            Self::Cache => "Cache",
            Self::Diagnostics => "Diagnostics",
            Self::Settings => "Settings",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
