//! Wire messages and portable path semantics shared by every crabfarm component.
//!
//! This crate has no networking, process execution or filesystem side effects.

pub mod paths;
pub mod proto;
pub mod reach;
pub mod status;
