//! Compiler classification, input collection and execution policy.
pub use crabfarm_platform::{config, proctree};
pub use crabfarm_protocol::{paths, proto};
pub mod artifacts;
pub mod envlearn;
pub mod esbuild;
pub mod guard;
pub mod inputs;
pub mod rewrite;
pub mod rustc_args;
pub mod toolchain;

pub mod cache_paths;
pub mod msvc_linking;
pub mod remote_workspace;
