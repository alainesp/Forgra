mod opencode;
mod deps {
    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(super) use super::guarded_fs as fs;
    pub(super) use std::collections::{BTreeMap, BTreeSet, VecDeque};
    #[cfg(not(all(test, feature = "tui-harness-tests")))]
    pub(super) use std::fs;
    pub(super) use std::io::{self, Cursor, Read, Write};
    pub(super) use std::path::{Path, PathBuf};
    pub(super) use std::sync::{Arc, Mutex};
    pub(super) use std::thread;
    pub(super) use std::time::{Duration, Instant, SystemTime};

    pub(super) use anyhow::{Context, Result, anyhow, bail};
    pub(super) use camino::{Utf8Path, Utf8PathBuf};
    #[cfg(not(windows))]
    pub(super) use crossterm::event;
    pub(super) use crossterm::event::{
        DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange, Event,
        KeyCode, KeyEvent, KeyEventKind, KeyModifiers, KeyboardEnhancementFlags, MouseButton,
        MouseEvent, MouseEventKind, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    };
    pub(super) use crossterm::execute;
    pub(super) use crossterm::terminal::{
        EnterAlternateScreen, LeaveAlternateScreen, enable_raw_mode,
    };
    pub(super) use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
    pub(super) use ratatui::Frame;
    pub(super) use ratatui::Terminal;
    pub(super) use ratatui::backend::CrosstermBackend;
    pub(super) use ratatui::layout::{Alignment, Constraint, Direction, Layout, Position, Rect};
    pub(super) use ratatui::style::{Color, Modifier, Style};
    pub(super) use ratatui::text::{Line, Span, Text};
    pub(super) use ratatui::widgets::{
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap,
    };
    pub(super) use serde::{Deserialize, Serialize};
    pub(super) use time::OffsetDateTime;
    pub(super) use tokio::sync::mpsc;
    pub(super) use tokio_util::sync::CancellationToken;
    pub(super) use tui_term::widget::PseudoTerminal;
    pub(super) use uuid::Uuid;

    pub(super) use crate::artifacts::{
        ArtifactStore, RequestUsageRecord, StepUsageMetrics, TaskDeliveryBranchMode,
        TaskDeliveryOptions, TaskKind, TaskMetadata, TaskStatus, current_utf8_dir, forgra_root,
        read_execution_task_metadata_or_quarantine, read_json, task_metadata_path, task_root,
        tasks_root, utf8_path_buf, write_json,
    };
    pub(super) use crate::codex_trust::{
        evaluate_codex_trust, revoke_codex_profile_trust, trust_codex_profile,
    };
    pub(super) use crate::command_display::{
        normalize_codex_shell_wrapper_lines, normalize_shell_command_display,
    };
    pub(super) use crate::doctor::{DoctorReport, HarnessCapability, run_doctor};
    pub(super) use crate::git::{GitRepo, WorktreePruneReport, discover_forgra_state_root};
    pub(super) use crate::github::{
        GitHubBacklogSource, GitHubPrMode, GitHubRepo, GitHubSettings, save_github_settings,
    };
    pub(super) use crate::harness_adapters::{
        ApprovalPolicy, CodexSandboxMode, CodexServiceTier, CodexServiceTierOverride,
        HarnessAdapterMap, HarnessExecution, HarnessExecutionControl, HarnessExecutionOutput,
        HarnessExecutionWorkspace, HarnessLiveAnswer, HarnessOptions, HarnessQuestionKind,
        HarnessRequest, HarnessTerminalSize, codex_approval_answer_approved,
        codex_approval_answer_text, codex_approval_decision, codex_approval_options,
        codex_approval_question, codex_approval_response_payload,
        codex_elicitation_response_payload, codex_live_answer_text, codex_user_input_questions,
        codex_user_question_id, codex_user_question_options, codex_user_question_text,
        normalize_codex_jsonl_display_text,
    };
    pub(super) use crate::harness_catalog::{
        CatalogRefresh, CodexFastCapability, HarnessCatalog, HarnessModel, load_tui_model_catalog,
    };
    pub(super) use crate::harness_config::{
        HARNESS_ROLE_INFOS, HarnessProfile, HarnessRoleInfo, ProjectEnvironmentConfig,
        ProjectEnvironmentSetup, default_profile_for_role, effective_profile_for_role,
        normalized_optional_value, profile_for_role_or_default, profile_name_for_role_or_default,
        update_role_profile_with_split,
    };
    pub(super) use crate::labels::{
        ConfiguredLabel, configured_label_color, display_label, display_labels, labels_match_text,
        normalize_label, parse_label_tokens, set_labels as set_task_labels,
    };
    pub(super) use crate::project_environment::{
        ProjectCommandEnvironment, resolve_project_environment,
    };
    pub(super) use crate::prompt_catalog::{
        PromptCatalog, PromptEntryStatus, PromptFamilyDefinition, PromptFamilyEntry,
        PromptFamilyRowId, PromptRiskLevel, PromptSnapshot, prompt_content_hash,
        warning_acknowledgments, warnings_are_acknowledged,
    };
    pub(super) use crate::queue::{
        QueueBlockedItem, QueueDrainReport, QueueExecutor, QueueExecutorOptions, QueueItem,
        QueueItemKind, QueueItemStatus, QueuePhase, QueueState, QueueStore,
        enqueue_git_command_with_stage_all, enqueue_priority_git_command_with_stage_all,
        enqueue_selected_paths_commit, enqueue_task_commit, enqueue_task_delivery_from_metadata,
        first_queue_blocker, has_runnable_pending_item, parse_git_queue_command,
        queue_work_eligible, reconcile_pending_task_deliveries,
    };
    pub(super) use crate::registry::WorkflowSummary;
    pub(super) use crate::runtime_config::{load_forgra_config, load_validated_forgra_config};
    pub(super) use crate::skills::SkillRegistry;
    pub(super) use crate::task_dependencies::evaluate_task_dependencies;
    pub(super) use crate::task_runner::{
        ActionableBlockedTaskRecovery, CheckpointSource, DisplayedConflictReview,
        StepHarnessOverride, StepSkillOverride, TaskControl, TaskEvent, TaskOptions, TaskOutcome,
        TaskRunner, actionable_blocked_task_recovery, answer_user_step_if_current, cleanup_task,
        dismiss_checkpoint_for_dashboard, override_blocking_review_approval,
        recoverable_graphless_workflow_task, reject_checkpoint,
    };
    pub(super) use crate::workflows::types::feature_suggestion_title_key;
    pub(super) use crate::workflows::types::{
        AuditCodebaseFinding, AuditCodebaseGap, AuditCodebaseModule, AuditCodebaseModulesResult,
        AuditCodebaseSummaryResult, FeatureSuggestion, FeatureSuggestionsResult,
        ForEachItemsResult, GitConflictResolutionCheckpoint, HarnessImageAttachment, HarnessKind,
        HarnessRole, ImplementationResult, PermissionPosture, ReviewMinimum, ReviewResultV3,
        RunTestsResult, Step, StepArtifactFormat, StepAutomationMode, StepCheckpointKind, StepKind,
        StepMode, ToolSpec, UserQuestionOption, UserQuestionPresentation, WorkflowGraph,
        WorkflowInput,
    };
    pub(super) use crate::workflows::{
        AUDIT_CODEBASE_MODULES_STEP_ID, AUDIT_CODEBASE_MODULES_WORKFLOW_ID,
        AUDIT_CODEBASE_PROMPT_WORKFLOW_ID, AUDIT_CODEBASE_SUMMARY_STEP_ID,
        AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID, FOR_EACH_EXTRACTOR_STEP_ID,
        FOR_EACH_EXTRACTOR_WORKFLOW_ID, SUGGEST_FEATURES_STEP_ID, SUGGEST_FEATURES_WORKFLOW_ID,
        built_in_registry,
    };
}

use self::deps::*;

mod active_task;
mod agent_session;
mod app;
mod ask_chat;
mod backlog;
mod review;
use review::*;
mod branch_picker;
mod charts;
mod chat_tree;
mod clipboard;
mod codex_session;
mod composer;
pub(crate) mod config;
mod dashboard;
mod diff_view;
mod expandable_cards;
mod explain;
mod explorer;
mod fix;
mod git_panel;
mod harness_limits;
pub(crate) mod image_history;
mod interactive;
mod interactive_sessions;
mod model_images;
mod notifications;
mod preview_layout;
mod reply;
use self::ask_chat::*;
mod limit_forecast;
mod markdown;
mod messages;
mod model_execution;
mod model_labels;
mod onboarding;
mod output_buffer;
mod owner;
mod panes;
mod permissions;
mod process;
mod project_launcher;
mod project_picker;
mod projections;
mod provider_health;
mod pty_tab;
mod queue_order;
mod queue_status;
mod queue_tab;
mod runtime;
mod scheduler;
mod selectable_text;
mod shared;
mod shell;
mod state;
mod tabs;
mod task_cost;
mod task_labels;
mod tasks;
mod terminal;
mod terminal_title;
mod transcript;
mod usage_limit_estimates;
mod workflows;
mod workspace_state;

use self::active_task::*;
use self::agent_session::*;
use self::backlog::*;
use self::branch_picker::*;
use self::charts::*;
use self::clipboard::*;
use self::codex_session::*;
use self::composer::*;
use self::config::*;
use self::diff_view::*;
use self::explorer::*;
use self::git_panel::*;
use self::harness_limits::*;
use self::interactive::*;
use self::interactive_sessions::*;
use self::limit_forecast::*;
use self::markdown::*;
use self::messages::*;
use self::model_labels::{model_label, model_labels};
use self::onboarding::*;
use self::output_buffer::*;
use self::owner::TuiOwnerLock;
use self::panes::*;
use self::process::*;
use self::project_launcher::*;
use self::project_picker::*;
use self::projections::*;
use self::provider_health::*;
use self::pty_tab::*;
use self::queue_status::*;
use self::scheduler::*;
use self::selectable_text::*;
use self::shared::*;
use self::shell::*;
use self::state::*;
use self::tabs::*;
use self::task_cost::*;
use self::task_labels::*;
use self::tasks::*;
use self::terminal::*;
use self::terminal_title::*;
use self::transcript::*;
use self::usage_limit_estimates::*;
use self::workflows::*;
use self::workspace_state::*;

pub use self::app::TuiApp;
pub use self::config::{tui_config_path, tui_state_path};
pub use self::runtime::run;
pub(crate) use self::terminal::restore_terminal_after_panic;

fn step_display_name(id: &str) -> &str {
    match id {
        "tests" => "Tests",
        "rework" => "Rework",
        _ => id,
    }
}

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) use scheduler::{
    assert_plan_subtask_launch, assert_plan_subtask_launch_choice, prepare_tui_launch,
    reopen_owning_tui, resume_task_with_owning_tui,
};

#[cfg(all(test, feature = "tui-harness-tests"))]
mod tests;

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) use tests::save_low_automatic_split_thresholds;

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(crate) mod guarded_fs;
