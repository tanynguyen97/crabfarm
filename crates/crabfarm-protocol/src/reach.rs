//! Reachability reported in status counters (not a new wire field).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Reach {
    #[default]
    Untried,
    Direct,
    DialBack,
    Failing,
}

impl Reach {
    pub fn code(self) -> u64 {
        match self {
            Self::Untried => 0,
            Self::Direct => 1,
            Self::DialBack => 2,
            Self::Failing => 3,
        }
    }

    pub fn from_code(code: u64) -> Self {
        match code {
            1 => Self::Direct,
            2 => Self::DialBack,
            3 => Self::Failing,
            _ => Self::Untried,
        }
    }
}
