pub(crate) mod acp;
pub mod agent_progress;
mod antigravity_limits;
pub mod artifacts;
pub mod automation;
pub(crate) mod bounded_http;
pub(crate) mod bounded_process;
mod checkout_gate;
mod claude;
pub mod cli;
pub(crate) mod codex_app_server;
pub(crate) mod codex_process_pool;
pub(crate) mod codex_semantic;
pub(crate) mod command_display;
pub(crate) mod commands;
pub(crate) mod conflict_resolution_prompt;
pub mod connectors;
pub mod crash;
mod diagnostic;
pub(crate) mod doctor;
pub mod explain_visual_store;
pub mod git;
pub mod github;
pub mod harness_adapters;
pub mod harness_catalog;
pub mod harness_config;
pub(crate) mod harness_output;
pub(crate) mod hashing;
pub(crate) mod id_validation;
mod json_object;
pub(crate) mod labels;
pub(crate) mod launch_manifest;
pub(crate) mod line_diff;
pub(crate) mod log_redaction;
mod muse;
mod opencode_limits;
pub(crate) mod path_containment;
pub(crate) mod plan_visual_runner;
pub mod plan_visual_store;
pub(crate) mod pr_ui_preview;
pub(crate) mod project_environment;
pub mod prompt_catalog;
pub mod queue;
pub(crate) mod rate_limits;
pub mod registry;
pub(crate) mod remote_tracker_prompt;
pub(crate) mod repo_temp;
pub(crate) mod runtime_config;
pub(crate) mod skills;
pub(crate) mod structured_output;
pub(crate) mod task_delivery;
pub(crate) mod task_dependencies;
pub mod task_options;
pub(crate) mod task_runner;
pub(crate) mod task_tests;
pub(crate) mod task_titles;
#[cfg(test)]
pub(crate) mod test_support;
pub mod tui;
pub(crate) mod ui_model;
pub(crate) mod ui_preview_runner;
pub mod ui_preview_store;
pub mod ui_preview_types;
pub(crate) mod user_questions;
mod workflow_steering;
pub mod workflows;
pub(crate) mod workspace;

pub async fn run() -> anyhow::Result<()> {
    if claude::private_command().await? {
        return Ok(());
    }
    crash::init();
    cli::run().await
}
