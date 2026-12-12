//! Workspace automation prepares ordinary workflow launches. The operator owns
//! fire state and admission, while each recovered task stays under its own
//! execution lock until the shared manifest executor finishes.

mod candidate;
mod launch;
mod lock;
mod operator;
mod schedule;
mod state;
mod tasks;
#[cfg(test)]
mod test_support;
mod tracker;
mod types;
mod validation;

pub use lock::{automation_lock_status, unlock_automation_lock};
pub use operator::{AutomationOperator, run_automation};
pub use state::{
    automation_lock_path, automation_root, automation_state_path, automation_status,
    load_automation_state, reset_automation_state, save_automation_state,
};
pub use types::*;
pub use validation::validate_automation_config;
