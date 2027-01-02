//! Wave 2 home for the frontend-agnostic workspace controller and state core
//! extracted from `TuiApp`.
//!
//! Implementations assembled here must preserve disk-free repainting,
//! background projection refreshes, and `guarded_fs` I/O boundaries without
//! importing terminal backend crates (`ratatui`, `crossterm`, `tui_term`).
