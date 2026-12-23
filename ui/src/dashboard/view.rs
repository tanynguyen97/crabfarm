//! Page composition and rendering retain typed actions and never call the backend.
mod activity;
mod activity_table;
mod canvas;
mod chrome;
pub(super) mod compile_chart;
pub(super) mod farm_map;
pub(super) mod machines;
mod pages;
mod projects;
mod widgets;

pub(super) use activity::ActivityCells;
pub(super) use pages::{buttons, display_path, relative_time};
#[cfg(test)]
pub(in crate::dashboard) use widgets::ACTIVITY_REASON_SIZE;
