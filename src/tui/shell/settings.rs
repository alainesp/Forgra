use super::*;

use crate::workflows::types::ReviewMinimum;

const AUTO_REWORK_LABELS: [&str; 4] = ["0 — Ask immediately", "1 — Default", "2", "3"];

const REVIEW_IMPACTS: [ReviewMinimum; 4] = [
    ReviewMinimum::Low,
    ReviewMinimum::Medium,
    ReviewMinimum::High,
    ReviewMinimum::Disabled,
];

mod catalog;
mod github_page;
mod input;
mod layout;
mod persist;
mod popover;
mod prompts;
mod render;
mod state;

pub(in crate::tui) use catalog::*;
pub(in crate::tui) use input::*;
pub(in crate::tui) use layout::*;
pub(in crate::tui) use persist::*;
pub(in crate::tui) use state::*;
