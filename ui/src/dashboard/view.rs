//! Page composition and rendering retain typed actions and never call the backend.
mod activity;
mod canvas;
mod chrome;
pub(super) mod farm_map;
pub(super) mod machines;
mod pages;
mod projects;
mod widgets;

pub(super) use pages::{buttons, display_path, local_time};
