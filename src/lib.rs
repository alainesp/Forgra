#![cfg_attr(all(test, not(feature = "tui-harness-tests")), allow(dead_code))]

pub mod artifacts;
pub mod automation;
pub(crate) mod bounded_http;
pub(crate) mod bounded_process;
pub mod cli;
#[allow(dead_code)]
pub(crate) mod codex_app_server;
pub(crate) mod codex_process_pool;
pub(crate) mod codex_semantic;
pub(crate) mod codex_trust;
pub(crate) mod command_display;
pub(crate) mod commands;
pub(crate) mod conflict_resolution_prompt;
pub mod connectors;
pub mod crash;
pub(crate) mod doctor;
pub mod git;
pub mod github;
pub mod harness_adapters;
pub mod harness_catalog;
pub mod harness_config;
pub(crate) mod harness_output;
pub(crate) mod id_validation;
pub(crate) mod labels;
pub(crate) mod launch_manifest;
pub(crate) mod line_diff;
pub(crate) mod log_redaction;
pub(crate) mod path_containment;
pub(crate) mod project_environment;
pub mod prompt_catalog;
pub mod queue;
pub(crate) mod rate_limits;
pub mod registry;
pub(crate) mod remote_tracker_prompt;
pub(crate) mod runtime_config;
mod session_usage;
#[allow(dead_code)]
pub(crate) mod skills;
pub(crate) mod structured_output;
pub(crate) mod task_checks;
pub(crate) mod task_delivery;
pub(crate) mod task_dependencies;
pub mod task_options;
#[allow(dead_code)]
pub(crate) mod task_runner;
pub(crate) mod task_titles;
#[cfg(test)]
pub(crate) mod test_support;
pub mod tui;
pub(crate) mod user_questions;
pub mod workflows;

pub async fn run() -> anyhow::Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "__antigravity_usage")
    {
        return session_usage::antigravity_callback();
    }
    crash::init();
    log_redaction::initialize_redaction_patterns();
    cli::run().await
}
