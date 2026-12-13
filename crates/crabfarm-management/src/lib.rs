//! Administration shared by CLI and UI, independent of the node runtime.
pub use crabfarm_compiler::{envlearn, toolchain};
pub use crabfarm_net::{discovery, farm, ipc, transport};
#[cfg(windows)]
pub use crabfarm_platform::winreg;
pub use crabfarm_platform::{config, pathenv, proctree, secfile, shell};
pub use crabfarm_protocol::proto;
pub use crabfarm_storage::{ccache, depgraph};
pub mod cache_admin;
pub mod cargo_cmd;
pub mod daemon;
pub mod doctor;
pub mod enable;
pub mod farm_admin;
pub mod remote_build;
pub mod repositories;
pub mod route;
pub mod service;
pub mod settings;
pub mod status;
pub mod ui;
pub mod update;

/// Shared lock, reachability and clock helpers; not the node runtime.
pub mod node {
    pub use crabfarm_platform::node_lock::NodeLock;
    pub use crabfarm_protocol::reach::Reach;

    pub fn unix_now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}
pub mod local_guidance;
pub mod machine_tests;
