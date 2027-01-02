use super::*;

use crate::harness_config::RefactorMinimum;
use crate::workflows::types::ReviewMinimum;

const AUTO_REWORK_LABELS: [&str; 4] = ["0 — Ask immediately", "1 — Default", "2", "3"];
pub(in crate::tui) const PLAN_CLASSIFICATION_LABELS: [&str; 2] = ["Enabled", "Disabled"];

pub(in crate::tui) const TASK_LABELING_LABELS: [&str; 2] = ["Enabled", "Disabled"];

pub(in crate::tui) fn task_labeling_hint(enabled: bool) -> &'static str {
    if enabled {
        "Selects labels from Label definitions for local tasks after Plan."
    } else {
        "Skips automatic task labeling after Plan."
    }
}

pub(in crate::tui) fn plan_classification_hint(enabled: bool) -> &'static str {
    if enabled {
        "Rates plan difficulty for models, Replan, Refactor, and auto-subtasks."
    } else {
        "Skips rating; uses 9–10 fallback and skips auto-subtasks."
    }
}

pub(in crate::tui) fn default_mode_approval_hint(policy: ApprovalPolicy) -> &'static str {
    match policy {
        ApprovalPolicy::Auto => "Uses provider or local checks; asks when undecided.",
        ApprovalPolicy::FullAccess => "Approves tool and command requests automatically.",
    }
}

pub(in crate::tui) fn model_questions_hint(
    mode: crate::harness_config::ModelQuestionMode,
) -> &'static str {
    match mode {
        crate::harness_config::ModelQuestionMode::WaitForUser => {
            "Asks you to answer every model question."
        }
        crate::harness_config::ModelQuestionMode::Recommended => {
            "Auto-answers explicit recommendations; other prompts wait."
        }
    }
}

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
        RefactorMinimum::Medium => "Automatically runs subtasks on 4+ Auto Plans.",
        RefactorMinimum::High => "Automatically runs subtasks on 7+ Auto Plans.",
        RefactorMinimum::XHigh => "Automatically runs subtasks only on 9+ Auto Plans.",
        RefactorMinimum::Disabled => "Disables automatic subtask execution.",
    }
}

pub(in crate::tui) fn difficulty_minimum_hint(
    step: &str,
    minimum: RefactorMinimum,
    classification_enabled: bool,
) -> String {
    if step == "Subtasks" {
        if !classification_enabled {
            return "Requires Plan classification.".to_owned();
        }
        return subtasks_minimum_hint(minimum).to_owned();
    }
    if !classification_enabled
        && matches!(
            minimum,
            RefactorMinimum::Medium | RefactorMinimum::High | RefactorMinimum::XHigh
        )
    {
        return format!(
            "Runs {step} on all plans (9–10 fallback while classification is disabled)."
        );
    }
    match minimum {
        RefactorMinimum::Low => format!("Runs {step} on all plans."),
        RefactorMinimum::Medium => format!("Runs {step} on 4+ plans."),
        RefactorMinimum::High => format!("Runs {step} on 7+ plans."),
        RefactorMinimum::XHigh => format!("Runs {step} only on 9+ plans."),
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
