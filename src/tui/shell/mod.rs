use super::*;

// Impl-only shell behavior.
mod actions;
mod input;
mod progress;
mod proposal;
#[allow(unused_imports)]
pub(in crate::tui) use super::{PendingPlanActivation, PendingPlanChoice, PlanChoice, PlanOrigin};
#[allow(unused_imports)]
pub(in crate::tui) use proposal::{PlanDialog, PlanProposal};
mod render;
mod tabs;

// Shared shell types and helpers exported through the facade.
mod dialogs;
mod model_picker;
mod palette;
mod settings;
mod types;
mod ui_util;
mod worktrees;

pub(in crate::tui) use {
    dialogs::*, model_picker::*, palette::*, settings::*, types::*, ui_util::*, worktrees::*,
};
