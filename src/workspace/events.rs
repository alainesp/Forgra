//! Wave 2 home for frontend-agnostic workspace events, commands, and background
//! update messages.
//!
//! Types introduced here decouple workspace state transitions and background
//! task/projection notifications from `crossterm` terminal events and `ratatui`
//! widget state.
