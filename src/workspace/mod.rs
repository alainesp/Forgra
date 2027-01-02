//! Frontend-agnostic workspace state, controller orchestration, and event routing.
//!
//! This module reserves the Wave 2 assembly home for workspace logic extracted
//! from `src/tui/`. Every submodule under `crate::workspace` must remain strictly
//! free of terminal backend crates (`ratatui`, `crossterm`, `tui_term`).

pub(crate) mod core;
pub(crate) mod events;
