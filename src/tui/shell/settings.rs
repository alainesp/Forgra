use super::*;

use crate::harness_config::RefactorMinimum;
use crate::workflows::types::ReviewMinimum;

const AUTO_REWORK_LABELS: [&str; 4] = ["0 — Ask immediately", "1 — Default", "2", "3"];

pub(in crate::tui) const MINIMUM_DIFFICULTIES: [RefactorMinimum; 5] = [
    RefactorMinimum::Low,
    RefactorMinimum::Medium,
    RefactorMinimum::High,
    RefactorMinimum::XHigh,
    RefactorMinimum::Disabled,
];

pub(in crate::tui) fn difficulty_minimum_step(action: SettingsAction) -> Option<&'static str> {
    match action {
        SettingsAction::MinimumReplanDifficulty => Some("Replan"),
        SettingsAction::MinimumAutoSubtaskDifficulty => Some("Subtasks"),
        SettingsAction::MinimumRefactorDifficulty => Some("Refactor"),
        _ => None,
    }
}

pub(in crate::tui) fn subtasks_minimum_hint(minimum: RefactorMinimum) -> &'static str {
    match minimum {
        RefactorMinimum::Low => "Automatically runs subtasks on all scored Auto Plans.",
        RefactorMinimum::Medium => {
            "Automatically runs subtasks on Medium, High and xHigh Auto Plans."
        }
        RefactorMinimum::High => "Automatically runs subtasks on High and xHigh Auto Plans.",
        RefactorMinimum::XHigh => "Automatically runs subtasks only on xHigh Auto Plans.",
        RefactorMinimum::Disabled => "Disables automatic subtask execution.",
    }
}

pub(in crate::tui) fn difficulty_minimum_hint(step: &str, minimum: RefactorMinimum) -> String {
    if step == "Subtasks" {
        return subtasks_minimum_hint(minimum).to_owned();
    }
    match minimum {
        RefactorMinimum::Low => format!("Runs {step} on all plans."),
        RefactorMinimum::Medium => format!("Runs {step} on Medium, High and xHigh plans."),
        RefactorMinimum::High => format!("Runs {step} on High and xHigh plans."),
        RefactorMinimum::XHigh => format!("Runs {step} only on xHigh plans."),
        RefactorMinimum::Disabled => format!("Skips {step}."),
    }
}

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
