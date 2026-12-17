//! Configuration, secure files and operating-system primitives.
pub use crabfarm_protocol::proto;
pub mod capture;
pub mod config;
pub mod node_lock;
pub mod pathenv;
pub mod proctree;
pub mod repository;
pub mod secfile;
pub mod settings_lock;
pub mod shell;
#[cfg(windows)]
pub mod winreg;
