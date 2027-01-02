use std::collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher};
use std::fmt::Write as _;
use std::fs;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use schemars::schema_for;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, FINAL_PATCH_SELECTOR, HarnessInvocationActual, HarnessInvocationAudit,
    HarnessInvocationStatus, StepAuxiliaryArtifactKind, StepStatus, StepTaskMetadata,
    StepUsageMetrics, StepUserAnswerKind, TRANSCRIPT_HARNESS_ANSWER_METHOD,
    TRANSCRIPT_HARNESS_ANSWER_NAME, TaskExecutionLock, TaskKind, TaskMetadata, TaskStatus,
    TranscriptEvent, TranscriptStreamCapture, TranscriptStreamKind, forgra_root,
    insert_patch_output_fields, normalize_existing_dir, read_execution_task_metadata_or_quarantine,
    read_json, reset_rework_descendants, task_metadata_path, tasks_root,
    transcript_source_has_semantic_markers, transcript_stderr_for_harness_response,
    transcript_stdout_for_harness_response, utf8_path_buf, validate_json,
};
#[cfg(test)]
use crate::artifacts::{TaskParentSubtask, TaskSubtaskRef, TaskSubtasks};

mod conflict_scope;
use crate::artifacts::{GIT_CONFLICT_CONTINUATION_FILE, GitConflictResolutionContinuation};
use crate::codex_process_pool::{CodexProcessOwner, CodexProcessPool};
use crate::conflict_resolution_prompt::{
    ConflictResolutionPromptInput, conflict_resolution_prompt_values, task_conflict_context,
};
use crate::git::{
    GitRepo, ReplayPatch, UntrackedPathCaptureBudgetExceeded, ensure_task_process_cwd,
    mirrored_task_process_cwd,
};
use crate::harness_adapters::{
    CodexJsonlDisplayFormatter, HarnessAdapterMap, HarnessExecution, HarnessExecutionControl,
    HarnessExecutionOutput, HarnessExecutionWorkspace, HarnessLiveAnswer, HarnessOptions,
    HarnessOutput, HarnessQuestionBatch, HarnessQuestionKind, HarnessRequest, HarnessResponse,
    HarnessStreamEvent,
};
use crate::harness_catalog::{HarnessCatalog, load_tui_model_catalog};
use crate::harness_config::{
    ForgraConfig, HarnessProfile, WorktreeConfig, effective_profile_from_base_with_preset,
};
use crate::launch_manifest::TUI_LAUNCH_MANIFEST;
use crate::log_redaction::{redact_command_args, redact_secrets};
use crate::path_containment::ContainmentRoots;
use crate::project_environment::{ProjectCommandEnvironment, resolve_project_environment};
use crate::prompt_catalog::{PromptCatalog, PromptValues};
use crate::queue::{
    RUNNING_TASK_DELIVERY_ITEM_ERROR, cancel_active_task_delivery_items_for_task,
    enqueue_task_delivery_from_metadata,
};
use crate::rate_limits::{
    DefaultProviderRateLimitReader, ProviderRateLimitDetails, ProviderRateLimitReader,
    ProviderRateLimitRequest, ProviderRateLimitStop, is_provider_rate_limit_stop,
    provider_rate_limit_error_details,
};
use crate::registry::WorkflowRegistry;
use crate::skills::{PinnedSkillSource, SkillRegistry, validate_skill_name};
use crate::task_dependencies::{
    DEPENDENCY_POLL_INTERVAL, EffectivePrerequisites, evaluate_task_dependencies,
    validate_task_dependencies,
};
use crate::task_options::{normalized_saved_options, restore_task_options, review_minimum};
use crate::task_tests::{
    AUTOMATIC_TEST_REWORK_PAUSED_NOTICE, DEFAULT_TEST_TIMEOUT, TaskTestReworkOutcome,
    TaskTestReworkRequest, TestCommandProgress, TestRunOptions, classify_failed_test,
    failed_tests_delivery_queue_warning, prepare_task_test_rework, run_test_commands,
    validate_delivery_rework,
};
use crate::task_titles::{first_compact_title, plan_title_from_markdown};
use crate::user_questions::{
    QueuedUserQuestion, read_queued_user_question, reconcile_question_for_step,
    reconcile_queued_user_question,
};
#[cfg(test)]
use crate::workflows::types::TestCommandResult;
use crate::workflows::types::{
    AuditCodebaseModulesResult, AuditCodebasePromptResult, AuditCodebaseSummaryResult,
    AuditConfidence, CollectPatchResult, CommitMessage, ConflictBlockerKind,
    ConflictResolutionResult, FeatureSuggestionsResult, FinalWorkflowResult, ForEachItemsResult,
    GateResult, GitConflictResolutionCheckpoint, HarnessImageAttachment, HarnessKind, HarnessRole,
    ImplementationFileLineStats, PermissionPosture, ResearchEvidenceKind, ResearchStatus,
    ReviewImpact, ReviewMinimum, ReviewResultV3, RunTestsResult, Step, StepArtifactFormat,
    StepAutomationMode, StepCheckpointKind, StepKind, StepMode, ToolSpec, UserQuestion,
    UserQuestionOption, UserQuestionPresentation, WorkflowGraph, WorkflowInput,
    feature_suggestion_title_key, validate_conflict_resolution_contract,
};
use conflict_scope::{Continuation, Phase};
pub(crate) use conflict_scope::{
    VerifiedConflictReview, conflict_display_text, conflict_review_text,
    pending_conflict_checkpoint, prepare_conflict_review_only, verified_conflict_review,
};

const USER_ABORT_ERROR: &str = "aborted by user";

pub(crate) fn is_user_abort_error(error: &str) -> bool {
    error.trim() == USER_ABORT_ERROR
}

pub(crate) mod blocked_worktree;
mod difficulty;
mod labeling;
pub(crate) use difficulty::{expected_plan_work, needs_rating, replan_eligible, saved_plan};
pub(crate) mod fix;
mod refactor;

pub(crate) struct InteractivePlan {
    pub plan: String,
    pub transcript: String,
    pub source: serde_json::Value,
    pub attachments: Vec<(String, Vec<u8>)>,
}
pub(crate) mod plan_models;
pub(crate) mod plan_subtasks;
pub(crate) mod review_effort;
mod types;
#[cfg(test)]
use self::types::{PreparedSubtaskGroup, SubtaskGroupExecutionMode, SubtaskSpec};
pub use self::types::{TaskControl, TaskEvent, TaskOutcome};
pub use crate::task_options::{StepHarnessOverride, StepSkillOverride, TaskOptions};

fn workflow_tests_step(graph: &WorkflowGraph) -> Option<&Step> {
    graph.steps().iter().find(|step| {
        step.id == "tests" && matches!(step.tool_spec(), Some(ToolSpec::RunTests { .. }))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ActionableBlockedTaskRecovery {
    AutomaticPlanSplit,
    Dependency,
    PreExecution,
    Checkpoint {
        step_id: String,
        presentation: UserQuestionPresentation,
    },
    GitConflictRecovery {
        step_id: String,
    },
    StaleHeadReplay {
        step_id: String,
    },
    LifecycleRefreshReplayFailure {
        step_id: String,
    },
    LiveAnswerChannelClosed {
        step_id: String,
    },
    PatchCaptureCleanup {
        step_id: String,
    },
}

const HARNESS_STREAM_BATCH_WINDOW: Duration = Duration::from_millis(50);
const HARNESS_STREAM_BATCH_BYTE_CAP: usize = 16 * 1024;
const TASK_WORKTREE_STEP_ID: &str = "run";
const RETRY_PREFLIGHT_PATCH: &str = "retry-preflight.patch";
const PENDING_CONFLICT: &str = "pending-conflict.json";
const PENDING_CONFLICT_PATCH: &str = "pending-conflict.patch";
const GIT_CONFLICT_RESULT_FILE: &str = "conflict_resolution_result.json";
const GIT_POST_CONFLICT_TESTS_FILE: &str = "post_conflict_tests.json";
const WORKTREE_REFRESH_GIT_APPLY_LOG: &str = "worktree_refresh_git_apply.log";
const CONFLICT_RESOLUTION_PROMPT_FILE: &str = "prompt.md";
const CONFLICT_RESOLUTION_OUTPUT_FILE: &str = "output.json";
const READONLY_WORKTREE_WARNING_FILE_PREFIX: &str = "readonly-worktree-warning-attempt";
const READONLY_WORKTREE_VIOLATION_FILE_PREFIX: &str = "readonly-worktree-violation-attempt";
const WORKFLOW_CONFLICT_STALE_HEAD_RETRIES: u32 = 3;
const IMPLEMENTATION_RETRY_INPUT: &str = "implementation-retry.json";
const IMPLEMENTATION_RETRY_ERROR_NOTE_CHAR_LIMIT: usize = 1200;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImplementationRetryInput {
    #[serde(default)]
    repair_answer_index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    process_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_prompt: Option<String>,
}

impl ImplementationRetryInput {
    fn resume(store: &ArtifactStore, metadata: &TaskMetadata, step: &Step) -> Result<Option<Self>> {
        if step.harness_role == Some(HarnessRole::WorkflowImplement)
            && let Some(state) = metadata.step(&step.id)
            && let Some(sequence) = state.retry_state.implementation_retry_execution
        {
            let execution = metadata
                .execution(sequence)
                .filter(|execution| execution.step_id == step.id)
                .context("missing implementation retry execution")?;
            let path = store
                .root()
                .join(&execution.execution_dir)
                .join(IMPLEMENTATION_RETRY_INPUT);
            return read_json(path).map(Some);
        }
        Ok(None)
    }
}

fn persisted_prompt_for_resumed_structured_retry(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step: &Step,
    base_prompt: &str,
) -> Result<Option<String>> {
    let Some(step_meta) = metadata.step(&step.id) else {
        return Ok(None);
    };
    if step_meta.status != StepStatus::Running
        || step_meta.retry_state.structured_repair_retries_used == 0
    {
        return Ok(None);
    }
    let prompt_path = store.prompt_path(&step.id);
    if !prompt_path.exists() {
        return Ok(None);
    }
    let prompt = fs::read_to_string(&prompt_path)
        .with_context(|| format!("reading persisted retry prompt {prompt_path}"))?;
    if prompt != base_prompt && prompt.starts_with(base_prompt) {
        Ok(Some(prompt))
    } else {
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetryCounter {
    Process,
    StructuredRepair,
    ImplementPreflightStaleHead,
    LifecycleRefreshStaleHead,
    GitPatchReplayStaleHead,
}

impl RetryCounter {
    fn limit(&self, step: &Step) -> u32 {
        match self {
            Self::Process => step.retries.process_retries,
            Self::StructuredRepair => step.retries.structured_repair_retries,
            Self::ImplementPreflightStaleHead
            | Self::LifecycleRefreshStaleHead
            | Self::GitPatchReplayStaleHead => WORKFLOW_CONFLICT_STALE_HEAD_RETRIES,
        }
    }

    fn used(&self, step_meta: &StepTaskMetadata) -> u32 {
        match self {
            Self::Process => step_meta.retry_state.process_retries_used,
            Self::StructuredRepair => step_meta.retry_state.structured_repair_retries_used,
            Self::ImplementPreflightStaleHead => {
                step_meta
                    .retry_state
                    .implement_preflight_stale_head_retries_used
            }
            Self::LifecycleRefreshStaleHead => {
                step_meta
                    .retry_state
                    .lifecycle_refresh_stale_head_retries_used
            }
            Self::GitPatchReplayStaleHead => {
                step_meta
                    .retry_state
                    .git_patch_replay_stale_head_retries_used
            }
        }
    }

    fn increment(&self, step_meta: &mut StepTaskMetadata) {
        match self {
            Self::Process => {
                step_meta.retry_state.process_retries_used =
                    step_meta.retry_state.process_retries_used.saturating_add(1);
            }
            Self::StructuredRepair => {
                step_meta.retry_state.structured_repair_retries_used = step_meta
                    .retry_state
                    .structured_repair_retries_used
                    .saturating_add(1);
            }
            Self::ImplementPreflightStaleHead => {
                step_meta
                    .retry_state
                    .implement_preflight_stale_head_retries_used = step_meta
                    .retry_state
                    .implement_preflight_stale_head_retries_used
                    .saturating_add(1);
            }
            Self::LifecycleRefreshStaleHead => {
                step_meta
                    .retry_state
                    .lifecycle_refresh_stale_head_retries_used = step_meta
                    .retry_state
                    .lifecycle_refresh_stale_head_retries_used
                    .saturating_add(1);
            }
            Self::GitPatchReplayStaleHead => {
                step_meta
                    .retry_state
                    .git_patch_replay_stale_head_retries_used = step_meta
                    .retry_state
                    .git_patch_replay_stale_head_retries_used
                    .saturating_add(1);
            }
        }
    }
}

fn retry_available(metadata: &TaskMetadata, step: &Step, counter: RetryCounter) -> Result<bool> {
    if step.harness_role == Some(HarnessRole::Refactor) {
        return Ok(false);
    }
    let step_meta = metadata.step(&step.id).ok_or_else(|| {
        anyhow!(
            "task metadata does not contain step '{}' for retry state",
            step.id
        )
    })?;
    Ok(counter.used(step_meta) < counter.limit(step))
}

fn consume_retry(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    counter: RetryCounter,
) -> Result<()> {
    metadata.update_step(&step.id, |step_meta| counter.increment(step_meta))?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn record_retry_attempt(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    counter: RetryCounter,
    retry_input: Option<&ImplementationRetryInput>,
) -> Result<()> {
    let started_at = OffsetDateTime::now_utc();
    let attempt = {
        let step = metadata.step_mut(step_id)?;
        counter.increment(step);
        step.record_attempt();
        step.attempts
    };
    let effort = metadata
        .step_executions
        .iter_mut()
        .rev()
        .find(|e| e.step_id == step_id)
        .and_then(|e| {
            if !e.requests.is_empty() {
                e.outcome = Some(StepStatus::Failed);
            }
            e.review_effort.clone()
        });
    if metadata.workflow_id == "plan_implement_review"
        && step_id == metadata.active_implementation()
    {
        use crate::artifacts::RetryCause;
        metadata.step_mut(step_id)?.retry_state.next_retry = match counter {
            RetryCounter::StructuredRepair => Some(RetryCause::Validation),
            RetryCounter::Process => Some(RetryCause::Process),
            _ => None,
        };
    }
    let sequence = metadata.record_step_execution_start(step_id, attempt, started_at);
    metadata.step_executions.last_mut().unwrap().review_effort = effort;
    if counter == RetryCounter::StructuredRepair
        && metadata
            .graph
            .as_ref()
            .is_some_and(|g| is_git_tool_step(g, step_id))
        && let Some(review) = &mut metadata.step_mut(step_id)?.retry_state.conflict_review
        && review.decision == crate::artifacts::ConflictReviewDecision::Approved
    {
        review.repair_execution = Some(sequence);
    }
    if let Some(input) = retry_input {
        let execution = metadata
            .execution(sequence)
            .context("missing retry execution")?;
        crate::artifacts::write_json(
            store
                .root()
                .join(&execution.execution_dir)
                .join(IMPLEMENTATION_RETRY_INPUT),
            input,
        )?;
        metadata
            .step_mut(step_id)?
            .retry_state
            .implementation_retry_execution = Some(sequence);
    }
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

/// The graph keeps its structural roles. Only the invocation and its previews
/// use a difficulty profile. A manual step inherits any missing fields from
/// the same profile as its chat preset.
pub(crate) fn automatic_roles(step: &Step, options: &TaskOptions) -> Option<[HarnessRole; 4]> {
    if options
        .harness_override_for_step(&step.id)
        .is_some_and(StepHarnessOverride::manual)
        || step
            .harness_role
            .is_some_and(|role| options.role_override(role).is_some())
    {
        return None;
    }
    crate::harness_config::DIFFICULTY_ROLES
        .into_iter()
        .find_map(|(role, family)| (Some(role) == step.harness_role).then_some(family))
}

pub(crate) fn selected_role(
    step: &Step,
    options: &TaskOptions,
    meta: &TaskMetadata,
) -> Option<HarnessRole> {
    role_for_rating(step, options, meta, difficulty::current(meta))
}
fn role_for_rating(
    step: &Step,
    options: &TaskOptions,
    meta: &TaskMetadata,
    rating: Option<crate::artifacts::Difficulty>,
) -> Option<HarnessRole> {
    use crate::artifacts::Difficulty;
    if options.uses_explain() && step.harness_role == Some(HarnessRole::WorkflowAsk) {
        return Some(HarnessRole::Explain);
    }
    if meta.workflow_id != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
        return step.harness_role;
    }
    let Some(family) = automatic_roles(step, options) else {
        return step.harness_role.map(HarnessRole::manual_profile);
    };
    let fallback = if meta.numeric_difficulty() {
        Difficulty::XHigh
    } else {
        Difficulty::High
    };
    family
        .into_iter()
        .zip(Difficulty::DESCENDING)
        .find_map(|(role, tier)| (tier == rating.unwrap_or(fallback)).then_some(role))
}

// Composer previews have no task yet. Existing tasks use only the roles reachable
// under the classifier contract frozen when they were created.
fn candidate_roles(
    family: [HarnessRole; 4],
    task: Option<&TaskMetadata>,
    classification_enabled: bool,
) -> impl Iterator<Item = HarnessRole> + use<> {
    let numeric = task.is_none_or(TaskMetadata::numeric_difficulty);
    let fallback = if numeric {
        crate::artifacts::Difficulty::XHigh
    } else {
        crate::artifacts::Difficulty::High
    };
    family
        .into_iter()
        .zip(crate::artifacts::Difficulty::DESCENDING)
        .filter_map(move |(role, tier)| {
            let reachable = if classification_enabled {
                numeric || tier != crate::artifacts::Difficulty::XHigh
            } else {
                tier == fallback
            };
            reachable.then_some(role)
        })
}

pub(crate) fn possible_step_profiles(
    task: Option<&TaskMetadata>,
    step: &Step,
    options: &TaskOptions,
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
) -> Vec<(Option<HarnessRole>, HarnessProfile)> {
    let resolve = |role| {
        (
            role,
            resolved_step_harness_profile(step, role, options, config, catalog),
        )
    };
    if options.uses_explain() {
        return vec![resolve(Some(HarnessRole::Explain))];
    }
    match automatic_roles(step, options) {
        Some(roles) => candidate_roles(roles, task, options.plan_classification_enabled)
            .map(|role| resolve(Some(role)))
            .collect(),
        None => vec![resolve(step.harness_role.map(HarnessRole::manual_profile))],
    }
}

pub(crate) fn resolved_step_harness_options(
    step: &Step,
    role: Option<HarnessRole>,
    run_options: &TaskOptions,
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
) -> (HarnessKind, HarnessOptions) {
    let profile = resolved_step_harness_profile(step, role, run_options, config, catalog);
    (profile.harness, profile.harness_options())
}

pub(crate) fn resolved_step_harness_profile(
    step: &Step,
    profile_role: Option<HarnessRole>,
    run_options: &TaskOptions,
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
) -> HarnessProfile {
    explained_profile(step, profile_role, run_options, config, catalog).0
}

fn explained_profile(
    step: &Step,
    profile_role: Option<HarnessRole>,
    run_options: &TaskOptions,
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
) -> (HarnessProfile, crate::artifacts::ModelSelection) {
    use crate::harness_adapters::ApprovalPolicy;

    if run_options.uses_explain() || profile_role == Some(HarnessRole::Explain) {
        let role = Some(HarnessRole::Explain);
        let base = crate::harness_config::profile_for_role_or_default(config, HarnessRole::Explain);
        let mut profile = effective_profile_from_base_with_preset(
            catalog,
            role,
            base.clone(),
            config.model_preset,
        );
        profile.approval_policy = Some(ApprovalPolicy::Auto);
        profile.codex_sandbox = None;
        profile.opencode_agent = None;
        let selection = explain_base(
            &step.id,
            role,
            &TaskOptions::default(),
            &base,
            &profile,
            config.model_preset,
        );
        return (profile, selection);
    }

    let difficulty_step = matches!(
        step.harness_role,
        Some(HarnessRole::WorkflowImplement | HarnessRole::WorkflowReview)
    );
    let mut profile = profile_role
        .map(|role| {
            let profile = configured_role_profile(role, run_options, config);
            let Some(legacy) = step
                .harness_role
                .filter(|original| *original != role)
                .and_then(|original| run_options.role_override(original))
            else {
                return profile;
            };
            // A legacy provider-only selection can inherit the Manual model
            // and effort only when the providers match.
            let mut saved = legacy.clone();
            if saved.model.is_none() && saved.harness.real_kind() == profile.harness.real_kind() {
                saved.model = profile.model;
                saved.effort = saved.effort.or(profile.effort);
            }
            saved
        })
        .unwrap_or_else(|| HarnessProfile {
            opencode_agent: None,
            harness: step.harness,
            model: None,
            effort: None,
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        });
    let id = crate::artifacts::configuration_id(&step.id);
    let origin = if run_options.approved_models.contains_key(id) {
        TaskApproval
    } else if matches!(
        run_options.launch_origin,
        crate::task_options::LaunchOrigin::Diagram | crate::task_options::LaunchOrigin::Backlog
    ) {
        Diagram
    } else {
        StepOverride
    };
    if let Some(explicit) = run_options.harness_override_for_step(&step.id) {
        if explicit.manual() {
            if explicit.follow_opencode_role
                && explicit.harness == Some(HarnessKind::OpenCode)
                && let Some(role) = profile_role
            {
                let selection = config.opencode_selection(role, &profile);
                profile.apply_step_model_settings(
                    explicit.harness,
                    &Some(selection.model),
                    &selection.effort,
                );
            } else {
                profile.apply_step_model_settings(
                    explicit.harness,
                    &explicit.model,
                    &explicit.effort,
                );
            }
            if difficulty_step
                && profile.harness.real_kind() == HarnessKind::Codex
                && explicit.effort.is_none()
                && let (Some(model), Some(effort)) = (&explicit.model, &profile.effort)
                && let Some(levels) = catalog.efforts_for_model(profile.harness, model)
                && !levels.is_empty()
                && !levels
                    .iter()
                    .any(|level| level.eq_ignore_ascii_case(effort))
            {
                profile.effort = None;
            }
        }
        if let Some(service_tier) = explicit.codex_service_tier {
            profile.codex_service_tier = Some(service_tier);
        }
        if explicit.codex_sandbox.is_some() {
            profile.codex_sandbox = explicit.codex_sandbox;
        }
        if explicit.approval_policy.is_some() {
            profile.approval_policy = explicit.approval_policy;
        }
    }
    let repair = run_options
        .repair_models
        .get(crate::artifacts::configuration_id(&step.id));
    if let Some(choice) = repair {
        if profile.harness.real_kind() != choice.harness {
            profile.effort = None;
            if choice.harness == HarnessKind::OpenCode
                && let Some(role) = profile_role
            {
                let base = configured_role_profile(role, run_options, config);
                config.opencode_selection(role, &base).apply(&mut profile);
            }
            profile.opencode_agent = None;
            profile.codex_service_tier = None;
            profile.codex_sandbox = None;
        }
        if let Some(effort) = &profile.effort
            && !review_effort::model_levels(catalog, choice.harness, &choice.model, profile_role)
                .map_or(
                    choice.harness == HarnessKind::OpenCode
                        && profile.model.as_ref() == Some(&choice.model),
                    |levels| levels.iter().any(|e| e.eq_ignore_ascii_case(effort)),
                )
        {
            profile.effort = None;
        }
        profile.harness = choice.harness;
        profile.model = Some(choice.model.clone());
        if choice.harness == HarnessKind::Antigravity {
            catalog.preview_antigravity_selection(&mut profile.model, &mut profile.effort);
        }
    }
    let base = profile.clone();
    let mut profile = effective_profile_from_base_with_preset(
        catalog,
        profile_role,
        profile,
        config.model_preset,
    );
    if difficulty_step
        && let Some(speed) = profile.codex_service_tier
        && let Some(compatible) = catalog.speed_downgrade(profile.model.as_deref(), speed)
    {
        profile.codex_service_tier = Some(compatible);
    }
    let opencode_ask = profile.harness.real_kind() == HarnessKind::OpenCode
        && profile_role == Some(HarnessRole::WorkflowAsk)
        && step.id == "ask"
        && step.permission == PermissionPosture::ReadOnly;
    if run_options.diagnostic.is_some() {
        profile.opencode_agent = None;
        profile.approval_policy = Some(ApprovalPolicy::Auto);
        profile.codex_sandbox = None;
    } else if opencode_ask && profile.approval_policy == Some(ApprovalPolicy::FullAccess) {
        profile.codex_sandbox = Some(crate::harness_adapters::CodexSandboxMode::ReadOnly);
    }
    let mut selection = explain_base(
        &step.id,
        profile_role,
        run_options,
        &base,
        &profile,
        config.model_preset,
    );
    use crate::artifacts::SelectionOrigin::*;
    if let Some(original) = step.harness_role.filter(|r| Some(*r) != profile_role)
        && let Some(legacy) = run_options.role_override(original)
    {
        selection.manual = true;
        selection.provider_origin = RoleOverride;
        if legacy.model.is_some() {
            selection.model_origin = RoleOverride;
        }
        if legacy.effort.is_some() {
            selection.effort_origin = RoleOverride;
        }
    }
    if let Some(explicit) = run_options
        .harness_override_for_step(&step.id)
        .filter(|o| o.manual())
    {
        selection.manual = true;
        if explicit.harness.is_some() {
            selection.provider_origin = origin;
        }
        if explicit.model.is_some() {
            selection.model_origin = origin;
        }
        if explicit.effort.is_some() {
            selection.effort_origin = origin;
        }
    }
    if repair.is_some() {
        selection.provider_origin = Rework;
        selection.model_origin = Rework;
    }
    (profile, selection)
}

fn explain_base(
    id: &str,
    role: Option<HarnessRole>,
    opts: &TaskOptions,
    base: &HarnessProfile,
    profile: &HarnessProfile,
    preset: crate::harness_config::ModelPreset,
) -> crate::artifacts::ModelSelection {
    use crate::artifacts::SelectionOrigin::*;
    let manual = role.and_then(|r| opts.role_override(r)).is_some();
    let origin = if manual { RoleOverride } else { Profile };
    let harness_kind = profile.harness.real_kind();
    let codex = harness_kind == HarnessKind::Codex;
    let default = if codex { Catalog } else { Provider };
    let preset_pair = crate::harness_config::preset_selection(harness_kind, preset, role);
    let model_origin = if base.model.is_some() {
        origin
    } else if preset_pair.is_some() {
        Profile
    } else {
        default
    };
    let effort_origin = if base.effort.is_some() {
        origin
    } else if let Some((_, preset_effort)) = preset_pair {
        if profile.harness.is_acp() && base.model.is_some() {
            // An explicit ACP model without effort uses provider-managed effort.
            Provider
        } else if codex
            && base.model.is_some()
            && profile
                .effort
                .as_deref()
                .is_some_and(|effort| !effort.eq_ignore_ascii_case(preset_effort))
        {
            Catalog
        } else {
            Profile
        }
    } else {
        default
    };
    crate::artifacts::ModelSelection {
        step: id.into(),
        role,
        manual,
        plan: None,
        difficulty: None,
        harness: harness_kind,
        model: profile.model.clone(),
        effort: profile.effort.clone(),
        provider_origin: origin,
        model_origin,
        effort_origin,
        fallback: None,
        rework: None,
        disabled: false,
    }
}

pub(crate) fn execution_forecast(
    meta: &TaskMetadata,
    graph: &WorkflowGraph,
    opts: &TaskOptions,
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
) -> Vec<crate::artifacts::ModelSelection> {
    let Some(plan) = meta.latest_step_execution("plan") else {
        return vec![];
    };
    let rating = match &plan.difficulty {
        None => None,
        Some(
            crate::artifacts::PlanClassification::Pending
            | crate::artifacts::PlanClassification::Submitted,
        ) => return vec![],
        Some(result) => meta.routing_tier(result),
    };
    ["implement", "refactor", "review"]
        .into_iter()
        .filter(|id| *id != "refactor" || opts.refactor_enabled(rating))
        .filter_map(|id| {
            let step = if id == "refactor" {
                meta.graph.as_ref()?.step(id)?
            } else {
                graph.step(id)?
            };
            if crate::task_options::builtin_review_step_disabled(
                &meta.workflow_id,
                &step.id,
                opts.review_minimum,
            ) || crate::task_options::disabled_builtin_review(meta, &step.id)
            {
                return Some(crate::artifacts::ModelSelection {
                    step: step.id.clone(),
                    role: None,
                    plan: Some(plan.sequence),
                    difficulty: rating,
                    manual: false,
                    harness: step.harness,
                    model: None,
                    effort: None,
                    provider_origin: crate::artifacts::SelectionOrigin::Profile,
                    model_origin: crate::artifacts::SelectionOrigin::Profile,
                    effort_origin: crate::artifacts::SelectionOrigin::Profile,
                    fallback: None,
                    rework: None,
                    disabled: true,
                });
            }
            let role = role_for_rating(step, opts, meta, rating);
            let mut selection = explained_profile(step, role, opts, config, catalog).1;
            selection.plan = Some(plan.sequence);
            selection.difficulty = rating;
            Some(selection)
        })
        .collect()
}

fn configured_role_profile(
    role: HarnessRole,
    run_options: &TaskOptions,
    config: &ForgraConfig,
) -> HarnessProfile {
    if let Some(profile) = run_options.role_override(role) {
        return profile.clone();
    }
    let mut profile = crate::harness_config::profile_for_role_or_default(config, role);
    if let Some(&saved) = run_options.profile_approvals.get(&role.manual_profile()) {
        profile.approval_policy = saved;
    }
    profile
}

fn resolved_role_profile(
    role: HarnessRole,
    run_options: &TaskOptions,
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
) -> HarnessProfile {
    effective_profile_from_base_with_preset(
        catalog,
        Some(role),
        configured_role_profile(role, run_options, config),
        config.model_preset,
    )
}

fn resolved_step_skill(step: &Step, run_options: &TaskOptions) -> Option<String> {
    if run_options.uses_explain() || step.harness_role == Some(HarnessRole::Replan) {
        return None;
    }
    let mut skill = step.skill.clone();
    if let Some(explicit) = run_options.harness_override_for_step(&step.id)
        && let Some(skill_override) = &explicit.skill
    {
        match skill_override {
            StepSkillOverride::None => skill = None,
            StepSkillOverride::Skill(name) => skill = Some(name.clone()),
        }
    }
    skill
}

fn step_emits_harness_request_with_skill(step: &Step) -> bool {
    matches!(
        &step.kind,
        StepKind::Harness
            | StepKind::Tool {
                tool: ToolSpec::Git { .. },
            }
    )
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SkillRoots {
    Shared,
    Claude,
    Copilot,
}

impl SkillRoots {
    fn for_harness(harness: HarnessKind) -> Option<Self> {
        match harness.real_kind() {
            HarnessKind::Codex | HarnessKind::Muse => Some(Self::Shared),
            HarnessKind::Claude => Some(Self::Claude),
            HarnessKind::Copilot => Some(Self::Copilot),
            _ => None,
        }
    }

    // Preserve existing pins. A colon cannot occur in a workflow step ID.
    fn key(self, step: &Step) -> String {
        let id = crate::artifacts::configuration_id(&step.id);
        match self {
            Self::Shared => id.to_owned(),
            Self::Claude => format!("claude:{id}"),
            Self::Copilot => format!("copilot:{id}"),
        }
    }
}

fn request_skill_source(
    metadata: &TaskMetadata,
    step: &Step,
    harness: HarnessKind,
    skill: Option<&str>,
) -> Option<PinnedSkillSource> {
    let name = skill?;
    let key = SkillRoots::for_harness(harness)?.key(step);
    metadata
        .pinned_skill_sources
        .get(&key)
        .filter(|pin| pin.name == name)
        .cloned()
}

fn verified_skill_pin(
    metadata: &TaskMetadata,
    step: &Step,
    skill: &str,
    roots: SkillRoots,
) -> Result<bool> {
    validate_skill_name(skill)
        .with_context(|| format!("invalid skill selected for step '{}'", step.id))?;
    let Some(pin) = metadata
        .pinned_skill_sources
        .get(&roots.key(step))
        .filter(|pin| pin.name == skill)
    else {
        return Ok(false);
    };
    pin.verify()
        .with_context(|| format!("validating pinned skill source for step '{}'", step.id))?;
    Ok(true)
}

fn reconcile_pinned_skill_sources(
    preparation_target: Option<&Utf8Path>,
    graph: &WorkflowGraph,
    run_options: &TaskOptions,
    harness_config: &ForgraConfig,
    catalog: &HarnessCatalog,
    metadata: &mut TaskMetadata,
    retry_step: Option<&str>,
) -> Result<bool> {
    let has_mutating_progress = has_mutating_workflow_progress(metadata, graph);
    let mut registries = BTreeMap::new();
    let mut changed = false;

    for step in graph.steps() {
        if !should_run_step(metadata, &step.id, retry_step) {
            continue;
        }
        if crate::task_options::builtin_review_step_disabled(
            &metadata.workflow_id,
            &step.id,
            run_options.review_minimum,
        ) || crate::task_options::disabled_builtin_review(metadata, &step.id)
        {
            continue;
        }
        if !step_emits_harness_request_with_skill(step) {
            continue;
        }
        // Different difficulty roles can select the same name from different
        // sources. Pin each reachable source before any mutating progress.
        let roots: BTreeSet<_> = if metadata
            .step("plan")
            .is_some_and(|plan| plan.status != StepStatus::Completed)
            || retry_step == Some("plan")
        {
            possible_step_profiles(Some(metadata), step, run_options, harness_config, catalog)
                .into_iter()
                .filter_map(|(_, p)| SkillRoots::for_harness(p.harness))
                .collect()
        } else {
            SkillRoots::for_harness(
                resolved_step_harness_profile(
                    step,
                    selected_role(step, run_options, metadata),
                    run_options,
                    harness_config,
                    catalog,
                )
                .harness,
            )
            .into_iter()
            .collect()
        };
        let skill = resolved_step_skill(step, run_options);
        for source in roots {
            let key = source.key(step);
            let Some(skill) = &skill else {
                if metadata.pinned_skill_sources.contains_key(&key) {
                    if has_mutating_progress {
                        bail!(
                            "cannot remove pinned skill source for step '{}' after mutating progress",
                            step.id
                        );
                    }
                    metadata.pinned_skill_sources.remove(&key);
                    changed = true;
                }
                continue;
            };
            if verified_skill_pin(metadata, step, skill, source)? {
                continue;
            }
            if has_mutating_progress {
                bail!(
                    "cannot create or change pinned skill source for step '{}' after mutating progress",
                    step.id
                );
            }
            let Some(target) = preparation_target else {
                bail!(
                    "missing or mismatched pinned skill source for step '{}'",
                    step.id
                );
            };
            let registry = match registries.entry(source) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let registry = match source {
                        SkillRoots::Claude => SkillRegistry::claude(target),
                        SkillRoots::Copilot => SkillRegistry::copilot(target),
                        SkillRoots::Shared => SkillRegistry::discover(target),
                    }
                    .with_context(|| format!("discovering skills for target '{target}'"))?;
                    entry.insert(registry)
                }
            };
            let pin = PinnedSkillSource::resolve(registry, skill)
                .with_context(|| format!("pinning skill selected for step '{}'", step.id))?;
            metadata.pinned_skill_sources.insert(key, pin);
            changed = true;
        }
    }
    Ok(changed)
}

fn has_mutating_workflow_progress(metadata: &TaskMetadata, graph: &WorkflowGraph) -> bool {
    metadata.steps.iter().any(|step_meta| {
        if matches!(step_meta.status, StepStatus::Pending | StepStatus::Skipped) {
            return false;
        }
        graph
            .step(&step_meta.id)
            .is_some_and(|step| step.mode == StepMode::Mutating)
    })
}

pub struct TaskRunner {
    registry: WorkflowRegistry,
    adapters: HarnessAdapterMap,
    rate_limit_reader: Arc<dyn ProviderRateLimitReader>,
    tracker_clients: crate::connectors::TrackerClaimClients,
}

#[derive(Clone)]
struct GraphExecutionOptions {
    storage_base: Utf8PathBuf,
    fix_only: bool,
    catalog_root: Utf8PathBuf,
    retry_step: Option<String>,
    recover_original_patch_step: Option<String>,
    run_options: TaskOptions,
    harness_config: ForgraConfig,
    model_catalog: HarnessCatalog,
    worktrees: WorktreeConfig,
    project_environment: ProjectCommandEnvironment,
    codex_process_owner: Option<Arc<CodexProcessOwner>>,
    label_definitions: Vec<crate::runtime_config::PromptLabelDefinition>,
}

struct GraphExecutionSettings {
    diagram: crate::runtime_config::tui_document::ValidatedWorkflowOverrides,
    storage_base: Utf8PathBuf,
    catalog_root: Utf8PathBuf,
    harness_config: ForgraConfig,
    model_catalog: HarnessCatalog,
    worktrees: WorktreeConfig,
    label_definitions: Vec<crate::runtime_config::PromptLabelDefinition>,
    pr_ui_preview: bool,
}

fn restore_invocation_profile(
    audit: &HarnessInvocationAudit,
    profile: &mut HarnessProfile,
    selection: &mut crate::artifacts::ModelSelection,
) {
    if profile.harness.real_kind() != audit.harness.real_kind() {
        profile.opencode_agent = None;
    }
    profile.harness = audit.harness;
    profile.model.clone_from(&audit.requested_model);
    profile.effort.clone_from(&audit.requested_effort);
    profile.codex_service_tier = crate::harness_adapters::CodexServiceTierOverride::ALL
        .into_iter()
        .find(|s| Some(s.requested_label()) == audit.requested_service_tier.as_deref());
    if let Some(saved) = &audit.selection {
        selection.clone_from(&saved.selection);
    } else {
        selection.harness = audit.harness.real_kind();
        selection.role = audit.role;
    }
}

pub(crate) struct ProspectiveModels {
    pub(crate) options: TaskOptions,
    pub(crate) config: ForgraConfig,
    pub(crate) catalog: HarnessCatalog,
    pub(crate) has_label_definitions: bool,
}

/// Background previews must use the same diagram and project preset snapshot.
pub(crate) fn prospective_models(
    base: &Utf8Path,
    meta: &TaskMetadata,
) -> Result<ProspectiveModels> {
    let root = review_effort::config_root(meta)?;
    let launch = crate::runtime_config::load_workflow_launch_config(&root, base)?;
    let options = restore_task_options(meta).with_diagram(&meta.workflow_id, Some(&launch.diagram));
    let (catalog, _) = load_tui_model_catalog(&root);
    Ok(ProspectiveModels {
        options,
        config: launch.config,
        catalog,
        has_label_definitions: !launch.label_definitions.is_empty(),
    })
}

fn prospective_metadata(base: &Utf8Path, meta: &TaskMetadata) -> Result<TaskMetadata> {
    let mut view = meta.clone();
    view.runtime_options = Some(restore_task_options(meta).effective(base, &meta.workflow_id)?);
    Ok(view)
}

impl GraphExecutionOptions {
    // Look up the invocation by its parent execution AND logical request. A Git
    // execution can contain requests for both the resolver and commit message.
    fn continuation(
        &self,
        store: &ArtifactStore,
        meta: &TaskMetadata,
        parent: &str,
        invocation: &str,
        cwd: &Utf8Path,
    ) -> Result<Option<HarnessInvocationAudit>> {
        if self.retry_step.as_deref() == Some(parent) {
            return Ok(None);
        }
        let acp = crate::harness_adapters::AcpRecovery::continues_invocation(
            store, parent, invocation, cwd,
        )?;
        let muse = crate::muse::Recovery::continuing(store, invocation, cwd)?;
        // Process retries append an empty execution. The preceding request can
        // itself be a failed continuation of an answered provider question.
        let mut requests = meta
            .step_executions
            .iter()
            .rev()
            .filter(|e| e.step_id == parent)
            .filter_map(|e| {
                e.requests
                    .iter()
                    .rev()
                    .find(|r| r.owner == e.sequence && r.selection.step == invocation)
                    .map(|r| (e, r))
            });
        let previous = requests.next();
        let waiting =
            previous.is_some_and(|(_, r)| r.status == HarnessInvocationStatus::WaitingForUser);
        if !acp && !muse && !waiting {
            // record_retry_attempt marks a superseded attempt failed without
            // completing the step. Do not look past a finished attempt.
            let retries = requests.take_while(|(e, _)| {
                e.outcome == Some(StepStatus::Failed) && e.completed_at.is_none()
            });
            for (exec, request) in previous.into_iter().chain(retries) {
                if request.status == HarnessInvocationStatus::Completed
                    || !request.selection.harness.uses_provider_defaults()
                {
                    break;
                }
                if exec.requests.iter().any(|r| {
                    r.selection.step == invocation
                        && r.status == HarnessInvocationStatus::WaitingForUser
                }) || store.has_provider_answer(exec.sequence, parent, invocation)?
                {
                    bail!("Missing provider recovery record. Use Retry to start a fresh request.");
                }
            }
            return Ok(None);
        }
        let audit = store
            .read_harness_invocations(parent)?
            .into_iter()
            .rev()
            .find(|a| {
                a.step_id == invocation
                    && previous.is_none_or(|(exec, request)| {
                        a.attempt == exec.attempt && a.invocation_index == request.index
                    })
            })
            .context("Missing original provider request. Use Retry to start a fresh request.")?;
        anyhow::ensure!(
            audit.cwd == cwd
                && acp == audit.harness.is_acp()
                && muse == (audit.harness.real_kind() == HarnessKind::Muse),
            "Cannot safely resume this provider request. Use Retry to start a fresh request."
        );
        Ok(Some(audit))
    }

    fn attempt_profile(
        &self,
        step: &Step,
        store: &ArtifactStore,
        meta: &TaskMetadata,
        cwd: &Utf8Path,
    ) -> Result<(HarnessProfile, crate::artifacts::ModelSelection, bool)> {
        let saved = self
            .continuation(store, meta, &step.id, &step.id, cwd)
            .context(crate::harness_adapters::approval::ApprovalStop)?;
        let role = saved
            .as_ref()
            .map_or_else(|| selected_role(step, &self.run_options, meta), |a| a.role);
        let (mut profile, mut selection) = explained_profile(
            step,
            role,
            &self.run_options,
            &self.harness_config,
            &self.model_catalog,
        );
        if let Some(audit) = &saved {
            restore_invocation_profile(audit, &mut profile, &mut selection);
            if let Some(roots) = SkillRoots::for_harness(profile.harness)
                && let Some(skill) = resolved_step_skill(step, &self.run_options)
                && !verified_skill_pin(meta, step, &skill, roots)
                    .context(crate::harness_adapters::approval::ApprovalStop)?
            {
                return Err(anyhow!("Missing pinned skill '{skill}' for the original request. Restore it before retrying."))
                    .context(crate::harness_adapters::approval::ApprovalStop);
            }
        }
        Ok((profile, selection, saved.is_some()))
    }

    // This view is private to execution. Only the locked launch snapshot is durable.
    fn refresh(&mut self, store: &ArtifactStore, meta: &mut TaskMetadata) -> Result<()> {
        let settings = load_graph_execution_settings(&self.catalog_root, &self.storage_base)?;
        let saved = meta.runtime_options.as_ref().unwrap_or(&self.run_options);
        let options = saved.with_diagram(&meta.workflow_id, Some(&settings.diagram));
        let graph = meta.runtime_graph().context("missing runtime graph")?;
        if reconcile_pinned_skill_sources(
            None,
            &graph,
            &options,
            &settings.harness_config,
            &settings.model_catalog,
            meta,
            self.retry_step.as_deref(),
        )? {
            store.write_runtime_metadata_preserving_user_fields(meta)?;
        }
        self.run_options = options;
        self.label_definitions = settings.label_definitions;
        self.harness_config = settings.harness_config;
        self.model_catalog = settings.model_catalog;
        Ok(())
    }
}

impl GraphExecutionSettings {
    fn snapshot_options(
        &self,
        mut options: TaskOptions,
        metadata: &mut TaskMetadata,
        graph: &WorkflowGraph,
    ) -> Result<TaskOptions> {
        options.max_auto_reworks = self.harness_config.review.max_auto_reworks;
        options.review_minimum = self.harness_config.review.minimum_impact;
        options.replan_minimum = self.harness_config.replan.minimum_difficulty;
        options.refactor_minimum = self.harness_config.refactor.minimum_difficulty;
        options.subtasks_minimum = self.harness_config.subtasks.minimum_difficulty;
        options.plan_classification_enabled = self.harness_config.classification.enabled;
        options.plan_labeling_enabled = self.harness_config.labeling.enabled;
        options.pr_ui_preview = self.pr_ui_preview;
        options.question_auto_answer = self.harness_config.questions.auto_answer;
        options.review_rework_effort = self.harness_config.review.rework_effort.unwrap_or_default();
        for step in graph.steps() {
            if options.uses_explain() {
                // Diagnostics never snapshot the Ask role's permission policy.
                continue;
            }
            let Some(role) = step.harness_role else {
                continue;
            };
            let conflict = (role == HarnessRole::Git).then_some(HarnessRole::ConflictResolution);
            let inherited = options
                .harness_override_for_step(&step.id)
                .is_none_or(|o| o.approval_policy.is_none())
                && options.role_override(role).is_none();
            let roles = automatic_roles(step, &TaskOptions::default())
                .into_iter()
                .flat_map(|family| {
                    candidate_roles(family, Some(metadata), options.plan_classification_enabled)
                })
                .chain([role.manual_profile()])
                .filter(|_| inherited)
                .chain(conflict);
            for role in roles {
                options.profile_approvals.entry(role).or_insert_with(|| {
                    crate::harness_config::profile_for_role_or_default(&self.harness_config, role)
                        .approval_policy
                });
            }
        }
        self.validate_images(
            metadata,
            graph,
            &options.with_diagram(&metadata.workflow_id, Some(&self.diagram)),
        )?;
        options.normalize_fresh_planning_automation(&metadata.workflow_id, graph);
        options.apply_to_fresh_metadata(metadata)?;
        Ok(options)
    }

    fn validate_images(
        &self,
        metadata: &TaskMetadata,
        graph: &WorkflowGraph,
        options: &TaskOptions,
    ) -> Result<()> {
        if metadata
            .input
            .as_ref()
            .is_some_and(|input| !input.image_attachments.is_empty())
        {
            validate_image_profiles(
                Some(metadata),
                graph,
                options,
                &self.harness_config,
                &self.model_catalog,
            )?;
        }
        Ok(())
    }
}

fn load_graph_execution_settings(
    config_base: &Utf8Path,
    storage_base: &Utf8Path,
) -> Result<GraphExecutionSettings> {
    let launch = crate::runtime_config::load_workflow_launch_config(config_base, storage_base)?;
    let harness_config = launch.config;
    let (model_catalog, _model_catalog_warning) = load_tui_model_catalog(config_base);
    let worktrees = harness_config.worktrees.clone();
    Ok(GraphExecutionSettings {
        diagram: launch.diagram,
        storage_base: storage_base.to_owned(),
        catalog_root: config_base.to_owned(),
        harness_config,
        model_catalog,
        worktrees,
        label_definitions: launch.label_definitions,
        pr_ui_preview: launch.pr_ui_preview,
    })
}

pub(crate) fn validate_workflow_image_input(
    target: &Utf8Path,
    graph: &WorkflowGraph,
    options: &TaskOptions,
) -> Result<()> {
    let repo = GitRepo::require(target)?;
    let settings = load_graph_execution_settings(&repo.root, &repo.root)?;
    let mut options = options.clone();
    if settings.harness_config.review.minimum_impact.is_disabled() {
        options.review_minimum = ReviewMinimum::Disabled;
    }
    options.plan_classification_enabled = settings.harness_config.classification.enabled;
    options.plan_labeling_enabled = settings.harness_config.labeling.enabled;
    options.pr_ui_preview = settings.pr_ui_preview;
    validate_image_profiles(
        None,
        graph,
        &options,
        &settings.harness_config,
        &settings.model_catalog,
    )
}

fn builtin_review_step_shape(step: &Step) -> bool {
    step.id == "review" && step.checkpoint_kind() == Some(StepCheckpointKind::ReviewResult)
}

fn validate_image_profiles(
    task: Option<&TaskMetadata>,
    graph: &WorkflowGraph,
    options: &TaskOptions,
    config: &ForgraConfig,
    catalog: &HarnessCatalog,
) -> Result<()> {
    let mut errors = Vec::new();
    for step in graph
        .steps()
        .iter()
        .filter(|step| matches!(step.kind, StepKind::Harness))
    {
        let disabled_review = builtin_review_step_shape(step)
            && (options.review_minimum.is_disabled()
                && task.is_none_or(|metadata| {
                    metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
                })
                || task.is_some_and(|metadata| {
                    crate::task_options::disabled_builtin_review(metadata, &step.id)
                }));
        if disabled_review
            || step.id == "replan"
            || (step.harness_role == Some(HarnessRole::Refactor)
                && task.is_none_or(|m| m.step("refactor").is_none()))
        {
            continue;
        }
        for (role, profile) in possible_step_profiles(task, step, options, config, catalog) {
            if let Err(error) =
                catalog.validate_image_input(profile.harness, profile.model.as_deref())
            {
                let name = role.map(crate::harness_config::role_id).unwrap_or(&step.id);
                errors.push(format!("{name}: {error:#}"));
            }
        }
    }
    if !errors.is_empty() {
        bail!("{}", errors.join("\n"));
    }
    Ok(())
}

pub(crate) fn retain_workflow_input_image_attachments(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
) -> Result<()> {
    let verify_for_ask = metadata.is_user_ask();
    let Some(input) = metadata.input.as_mut() else {
        return Ok(());
    };
    if input.image_attachments.is_empty() {
        return Ok(());
    }

    let attachments_dir = store.attachments_dir();
    fs::create_dir_all(&attachments_dir)?;
    for (index, attachment) in input.image_attachments.iter_mut().enumerate() {
        let source = workflow_image_attachment_source_path(store, &attachment.path)?;
        let file_name = if verify_for_ask {
            let digest = crate::hashing::sha256_hex(&fs::read(&source)?);
            format!("image-{:02}-sha256-{digest}.png", index + 1)
        } else {
            format!("image-{:02}.png", index + 1)
        };
        let destination = attachments_dir.join(&file_name);
        if source != destination {
            fs::copy(&source, &destination).with_context(|| {
                format!(
                    "copying image attachment '{}' from {source} to {destination}",
                    attachment.name
                )
            })?;
        }
        attachment.path = Utf8PathBuf::from(format!("attachments/{file_name}"));
    }
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn workflow_image_attachments_for_request(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
) -> Result<Vec<HarnessImageAttachment>> {
    let Some(input) = metadata.input.as_ref() else {
        return Ok(Vec::new());
    };
    input
        .image_attachments
        .iter()
        .map(|attachment| {
            let mut attachment = attachment.clone();
            attachment.path = workflow_image_attachment_request_path(store, &attachment.path)?;
            Ok(attachment)
        })
        .collect()
}

fn workflow_image_attachment_source_path(
    store: &ArtifactStore,
    path: &Utf8Path,
) -> Result<Utf8PathBuf> {
    match workflow_image_attachment_task_path(store, path) {
        Ok(path) => Ok(path),
        Err(task_error) => match workflow_image_attachment_staging_roots(store)? {
            Some(roots) => {
                roots.resolve_existing_file(store.root(), path, "workflow image attachment")
            }
            None => Err(task_error),
        },
    }
}

fn workflow_image_attachment_staging_roots(
    store: &ArtifactStore,
) -> Result<Option<ContainmentRoots>> {
    let storage_base = store.storage_base()?;
    let mut roots = Vec::new();
    for root in [
        forgra_root(&storage_base)
            .join("tmp")
            .join("composer-attachments"),
        forgra_root(&storage_base)
            .join("backlog")
            .join("attachments"),
    ] {
        if root.is_dir() {
            roots.push(root);
        }
    }
    if roots.is_empty() {
        return Ok(None);
    }
    Ok(Some(ContainmentRoots::from_existing_dirs(
        roots
            .iter()
            .map(|root| (root.as_path(), "workflow image attachment root")),
    )?))
}

pub(crate) fn workflow_image_attachment_request_path(
    store: &ArtifactStore,
    path: &Utf8Path,
) -> Result<Utf8PathBuf> {
    workflow_image_attachment_task_path(store, path)
}

fn workflow_image_attachment_task_path(
    store: &ArtifactStore,
    path: &Utf8Path,
) -> Result<Utf8PathBuf> {
    let attachments_dir = store.attachments_dir();
    let attachment_roots = ContainmentRoots::from_existing_dirs([(
        attachments_dir.as_path(),
        "workflow image attachment root",
    )])?;
    let task_roots =
        ContainmentRoots::from_existing_dirs([(store.root(), "workflow image task root")])?;
    let attachment_path =
        attachment_roots.resolve_existing_file(store.root(), path, "workflow image attachment")?;
    task_roots.resolve_existing_file(store.root(), &attachment_path, "workflow image attachment")
}

#[derive(Debug)]
enum StepDisposition {
    PlanGroupPublished,
    Continue,
    WaitingForUser,
    ReworkFrom(String),
    Blocked(String),
    BlockedImmediate(String),
    Stopped,
}

// A resolver can pause after staging part (or all) of the conflict. Preserve the
// original apply result and paths so resuming never recaptures a conflicted diff.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingPatchConflict {
    worktree: Utf8PathBuf,
    target_head: String,
    conflicts: Vec<String>,
    apply: crate::git::GitCommandOutput,
    // Git steps keep original.patch separately.
    original_patch_sha256: Option<String>,
}

impl PendingPatchConflict {
    fn read_original_patch(&self, phase_file: &Utf8Path) -> Result<Option<Vec<u8>>> {
        let Some(expected) = &self.original_patch_sha256 else {
            return Ok(None);
        };
        let path = phase_file.with_file_name(PENDING_CONFLICT_PATCH);
        let bytes =
            fs::read(&path).with_context(|| format!("reading pending conflict patch {path}"))?;
        anyhow::ensure!(
            crate::hashing::sha256_hex(&bytes) == *expected,
            "Pending conflict patch changed"
        );
        Ok(Some(bytes))
    }
}

// pending-conflict.json is the commit marker for pending-conflict.patch, so
// remove it first; an interrupted cleanup then leaves only an unused patch.
fn remove_pending_conflict_files(dir: &Utf8Path) -> Result<()> {
    crate::artifacts::remove_file_if_exists(dir.join(PENDING_CONFLICT))?;
    crate::artifacts::remove_file_if_exists(dir.join(PENDING_CONFLICT_PATCH))?;
    Ok(())
}

struct PatchReplay {
    phase_file: Utf8PathBuf,
    pending: Option<PendingPatchConflict>,
}

impl PatchReplay {
    fn load(
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        step: &Step,
        cwd: &Utf8Path,
    ) -> Result<Self> {
        let execution = metadata
            .latest_step_execution(&step.id)
            .context("missing patch replay execution")?;
        let phase_file = store
            .root()
            .join(&execution.execution_dir)
            .join(PENDING_CONFLICT);
        let pending = if phase_file.try_exists()? {
            let saved: PendingPatchConflict = read_json(&phase_file)?;
            anyhow::ensure!(
                saved.worktree == cwd,
                "paused conflict resolver belongs to {}",
                saved.worktree
            );
            GitRepo::ensure_head_at(cwd, &saved.target_head, "paused conflict resolver worktree")?;
            Some(saved)
        } else {
            None
        };
        Ok(Self {
            phase_file,
            pending,
        })
    }

    fn clear_pending(&self) -> Result<()> {
        remove_pending_conflict_files(
            self.phase_file
                .parent()
                .context("missing pending conflict directory")?,
        )
    }

    // Older ACP pauses saved the failed apply log and the index, before the dedicated
    // phase file existed. Recover the original paths even if the resolver staged one.

    fn prepare_worktree(
        &self,
        repo: &GitRepo,
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        options: &GraphExecutionOptions,
        logs: &mut StepLogBuffer,
        phase: &str,
    ) -> Result<String> {
        if let Some(saved) = &self.pending {
            logs.push_stdout("resuming conflict resolver in retained worktree");
            return Ok(saved.target_head.clone());
        }
        let target_head = repo.head_sha()?;
        logs.push_stdout(&format!(
            "{phase}: resetting worktree to target HEAD {target_head}"
        ));
        shutdown_codex_process_before_worktree_reset(options)?;
        GitRepo::reset_worktree_to(cwd, &target_head)
            .with_context(|| format!("resetting workflow worktree to target HEAD {target_head}"))?;
        ensure_task_process_cwd(process_cwd)?;
        Ok(target_head)
    }

    fn apply(
        &mut self,
        cwd: &Utf8Path,
        target_head: &str,
        patch: ReplayPatch<'_>,
        touched_paths: &BTreeSet<String>,
    ) -> Result<(crate::git::GitCommandOutput, Vec<String>)> {
        if let Some(saved) = self.pending.take() {
            return Ok((saved.apply, saved.conflicts));
        }
        let (apply, conflicts) = GitRepo::replay_patch_at(cwd, target_head, patch, touched_paths)?;
        if !conflicts.is_empty() {
            // Publish the patch bytes before the JSON marker that references them.
            let patch_file = self.phase_file.with_file_name(PENDING_CONFLICT_PATCH);
            let original_patch_sha256 = match patch {
                ReplayPatch::Bytes(bytes) => {
                    crate::artifacts::write_atomic_bytes(&patch_file, bytes)?;
                    Some(crate::hashing::sha256_hex(bytes))
                }
                ReplayPatch::File(_) => {
                    crate::artifacts::remove_file_if_exists(&patch_file)?;
                    None
                }
            };
            crate::artifacts::write_json(
                &self.phase_file,
                &PendingPatchConflict {
                    worktree: cwd.to_owned(),
                    target_head: target_head.to_owned(),
                    conflicts: conflicts.clone(),
                    apply: crate::git::GitCommandOutput {
                        stdout: redact_secrets(&apply.stdout),
                        stderr: redact_secrets(&apply.stderr),
                        ..apply.clone()
                    },
                    original_patch_sha256,
                },
            )?;
        }
        Ok((apply, conflicts))
    }
}

struct ConflictResolutionTextArtifact {
    file_name: &'static str,
    text: String,
    kind: StepAuxiliaryArtifactKind,
}

struct ConflictResolutionHarnessOutcome {
    response: HarnessResponse,
    resolution: ConflictResolutionResult,
    execution_sequence: u32,
}

#[derive(Debug)]
enum LifecycleWorktreeRefreshOutcome {
    Waiting,
    Ready,
    Blocked(String),
}

#[derive(Debug)]
enum ImplementPreflightOutcome {
    Waiting,
    HardBlock(String),
    Ready { prompt_note: Option<String> },
    Blocked(String),
}

#[derive(Default)]
struct StepLogBuffer {
    stdout: String,
    stderr: String,
    segments: Vec<StepLogSegment>,
    flushed_segments: usize,
    flushed_stdout_len: usize,
    flushed_stderr_len: usize,
}

struct StepLogSegment {
    kind: TranscriptStreamKind,
    text: String,
}

impl StepLogBuffer {
    fn push_response(&mut self, response: &HarnessResponse) {
        self.append_stdout_log(&response.stdout);
        self.append_stderr_log(&response.stderr);
    }

    fn push_git_output(&mut self, output: &crate::git::GitCommandOutput) {
        if let Some(code) = output.status_code {
            self.push_stdout(&format!("git status: {code}"));
        } else {
            self.push_stdout("git status: unknown");
        }
        self.push_stdout(&redact_secrets(&output.stdout));
        self.push_stderr(&redact_secrets(&output.stderr));
    }

    fn push_tests(&mut self, tests: &RunTestsResult) {
        self.push_stdout(&format!("{}\n", tests.summary));
        for result in &tests.commands {
            self.append_stdout_log(&format!("test: {}\n", result.command.join(" ")));
            self.append_stdout_log(&result.stdout);
            self.append_stderr_log(&result.stderr);
        }
    }

    fn push_stdout(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let normalized = normalized_log_text(text);
        self.stdout.push_str(&normalized);
        self.segments.push(StepLogSegment {
            kind: TranscriptStreamKind::Stdout,
            text: normalized,
        });
    }

    fn push_stderr(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let normalized = normalized_log_text(text);
        self.stderr.push_str(&normalized);
        self.segments.push(StepLogSegment {
            kind: TranscriptStreamKind::Stderr,
            text: normalized,
        });
    }

    fn append_stdout_log(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.stdout.push_str(&normalized_log_text(text));
    }

    fn append_stderr_log(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.stderr.push_str(&normalized_log_text(text));
    }

    fn flush_attempt_transcript(
        &mut self,
        store: &ArtifactStore,
        step_id: &str,
        attempt: u32,
    ) -> Result<()> {
        store.append_attempt_transcript_events(
            step_id,
            attempt,
            self.segments[self.flushed_segments..]
                .iter()
                .map(|segment| {
                    TranscriptEvent::tool_output(
                        Some(format!("workflow/{}", segment.kind.label())),
                        Some("workflow".to_owned()),
                        segment.text.clone(),
                    )
                }),
        )?;
        self.flushed_segments = self.segments.len();
        Ok(())
    }

    fn flush_logs(&mut self, store: &ArtifactStore, step_id: &str) -> Result<()> {
        if self.flushed_stdout_len < self.stdout.len() {
            store.append_stdout_log(step_id, &self.stdout[self.flushed_stdout_len..])?;
            self.flushed_stdout_len = self.stdout.len();
        }
        if self.flushed_stderr_len < self.stderr.len() {
            store.append_stderr_log(step_id, &self.stderr[self.flushed_stderr_len..])?;
            self.flushed_stderr_len = self.stderr.len();
        }
        Ok(())
    }
}

impl TranscriptStreamKind {
    fn label(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

fn normalized_log_text(text: &str) -> String {
    let mut normalized = text.to_owned();
    if !normalized.ends_with('\n') {
        normalized.push('\n');
    }
    normalized
}

#[derive(Debug)]
struct WorktreeStatusSnapshot {
    cwd: Utf8PathBuf,
    status: String,
    paths: BTreeMap<String, ReadOnlyChangedPathKind>,
    fingerprints: BTreeMap<String, Option<u64>>,
}

impl WorktreeStatusSnapshot {
    fn capture(cwd: &Utf8Path) -> Result<Self> {
        let status = crate::git::run_git_at(cwd, ["status", "--porcelain=v1"])?;
        let paths = parse_read_only_porcelain_paths(&status);
        let fingerprints = fingerprint_read_only_paths(cwd, paths.keys())?;
        Ok(Self {
            cwd: cwd.to_path_buf(),
            status,
            paths,
            fingerprints,
        })
    }
}

#[derive(Debug)]
pub(crate) struct ReadOnlyWorktreeGuard {
    before: WorktreeStatusSnapshot,
    worktree_head: String,
    baseline_patch: Vec<u8>,
}

impl ReadOnlyWorktreeGuard {
    pub(crate) fn capture(cwd: &Utf8Path) -> Result<Self> {
        Ok(Self {
            before: WorktreeStatusSnapshot::capture(cwd)?,
            worktree_head: GitRepo::head_sha_at(cwd)?,
            baseline_patch: GitRepo::diff_binary_without_index_mutation(cwd)?,
        })
    }

    pub(crate) fn detect_warning(
        &self,
        label: &str,
        step_id: &str,
        attempt: u32,
    ) -> Result<Option<ReadOnlyWorktreeWarning>> {
        let after = WorktreeStatusSnapshot::capture(&self.before.cwd)?;
        if after.status == self.before.status && after.fingerprints == self.before.fingerprints {
            return Ok(None);
        }
        let changed_paths = classify_read_only_worktree_changes(&self.before, &after);
        if changed_paths.is_empty() {
            return Ok(None);
        }
        let summary = format!(
            "{label} modified git-visible files in the workflow worktree '{}': {}",
            self.before.cwd,
            changed_paths.summary()
        );
        Ok(Some(ReadOnlyWorktreeWarning {
            step_id: step_id.to_owned(),
            attempt,
            summary,
            worktree_head: self.worktree_head.clone(),
            before_porcelain_status: self.before.status.clone(),
            after_porcelain_status: after.status,
            before_fingerprints: self.before.fingerprints.clone(),
            after_fingerprints: after.fingerprints,
            changed_paths,
        }))
    }

    pub(crate) fn restore_baseline(&self) -> Result<()> {
        GitRepo::reset_worktree_to(&self.before.cwd, &self.worktree_head).with_context(|| {
            format!(
                "resetting read-only worktree '{}' to captured HEAD {}",
                self.before.cwd, self.worktree_head
            )
        })?;
        if crate::git::is_blank_patch(&self.baseline_patch) {
            return Ok(());
        }
        let apply = GitRepo::apply_patch_three_way_stdin_at(&self.before.cwd, &self.baseline_patch)
            .with_context(|| "reapplying captured read-only baseline patch")?;
        if !apply.success {
            bail!(
                "reapplying captured read-only baseline patch failed: {}",
                git_command_output_text(&apply)
            );
        }
        Ok(())
    }
}

/// Non-destructive observer for live user checkouts: captures status only,
/// never resets or cleans the checkout.
#[derive(Debug)]
pub(crate) struct CheckoutChangeObserver {
    before: WorktreeStatusSnapshot,
}

impl CheckoutChangeObserver {
    pub(crate) fn capture(cwd: &Utf8Path) -> Result<Self> {
        Ok(Self {
            before: WorktreeStatusSnapshot::capture(cwd)?,
        })
    }

    pub(crate) fn detect_warning(&self, label: &str) -> Result<Option<String>> {
        let after = WorktreeStatusSnapshot::capture(&self.before.cwd)?;
        if after.status == self.before.status && after.fingerprints == self.before.fingerprints {
            return Ok(None);
        }
        let changed_paths = classify_read_only_worktree_changes(&self.before, &after);
        if changed_paths.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!(
            "{label} modified git-visible files in the live checkout '{}': {}",
            self.before.cwd,
            changed_paths.summary()
        )))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadOnlyChangedPathKind {
    Created,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ReadOnlyWorktreeWarning {
    step_id: String,
    attempt: u32,
    pub(crate) summary: String,
    worktree_head: String,
    before_porcelain_status: String,
    after_porcelain_status: String,
    before_fingerprints: BTreeMap<String, Option<u64>>,
    after_fingerprints: BTreeMap<String, Option<u64>>,
    changed_paths: ReadOnlyWorktreeWarningChangedPaths,
}

#[derive(Debug, Clone, Default, Serialize)]
struct ReadOnlyWorktreeWarningChangedPaths {
    created: Vec<String>,
    modified: Vec<String>,
    deleted: Vec<String>,
}

impl ReadOnlyWorktreeWarningChangedPaths {
    fn is_empty(&self) -> bool {
        self.created.is_empty() && self.modified.is_empty() && self.deleted.is_empty()
    }

    fn push(&mut self, kind: ReadOnlyChangedPathKind, path: String) {
        match kind {
            ReadOnlyChangedPathKind::Created => self.created.push(path),
            ReadOnlyChangedPathKind::Modified => self.modified.push(path),
            ReadOnlyChangedPathKind::Deleted => self.deleted.push(path),
        }
    }

    fn summary(&self) -> String {
        format!(
            "{} created, {} modified, {} deleted",
            self.created.len(),
            self.modified.len(),
            self.deleted.len()
        )
    }
}

fn parse_read_only_porcelain_paths(status: &str) -> BTreeMap<String, ReadOnlyChangedPathKind> {
    let mut paths = BTreeMap::new();
    for line in status.lines().filter(|line| !line.trim().is_empty()) {
        let bytes = line.as_bytes();
        if bytes.len() < 4 {
            continue;
        }
        let index_status = bytes[0] as char;
        let worktree_status = bytes[1] as char;
        let path_text = &line[3..];
        if path_text.is_empty() {
            continue;
        }
        if (matches!(index_status, 'R' | 'C') || matches!(worktree_status, 'R' | 'C'))
            && let Some((old_path, new_path)) = path_text.split_once(" -> ")
        {
            paths.insert(old_path.to_owned(), ReadOnlyChangedPathKind::Deleted);
            paths.insert(new_path.to_owned(), ReadOnlyChangedPathKind::Created);
            continue;
        }
        paths.insert(
            path_text.to_owned(),
            read_only_path_kind(index_status, worktree_status),
        );
    }
    paths
}

fn read_only_path_kind(index_status: char, worktree_status: char) -> ReadOnlyChangedPathKind {
    if index_status == '?'
        || worktree_status == '?'
        || index_status == 'A'
        || worktree_status == 'A'
    {
        ReadOnlyChangedPathKind::Created
    } else if index_status == 'D' || worktree_status == 'D' {
        ReadOnlyChangedPathKind::Deleted
    } else {
        ReadOnlyChangedPathKind::Modified
    }
}

fn fingerprint_read_only_paths<'a>(
    cwd: &Utf8Path,
    paths: impl Iterator<Item = &'a String>,
) -> Result<BTreeMap<String, Option<u64>>> {
    let mut fingerprints = BTreeMap::new();
    for path in paths {
        fingerprints.insert(path.clone(), fingerprint_read_only_path(cwd, path)?);
    }
    Ok(fingerprints)
}

fn fingerprint_read_only_path(cwd: &Utf8Path, path: &str) -> Result<Option<u64>> {
    let full_path = cwd.join(path);
    if !full_path.exists() {
        return Ok(None);
    }
    let mut hasher = DefaultHasher::new();
    hash_read_only_path(full_path.as_std_path(), &mut hasher)?;
    Ok(Some(hasher.finish()))
}

fn hash_read_only_path(path: &Path, hasher: &mut DefaultHasher) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("reading metadata for git-visible path {}", path.display()))?;
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        "symlink".hash(hasher);
        fs::read_link(path)
            .with_context(|| format!("reading symlink {}", path.display()))?
            .to_string_lossy()
            .hash(hasher);
    } else if metadata.is_dir() {
        "dir".hash(hasher);
        let mut entries = fs::read_dir(path)
            .with_context(|| format!("reading directory {}", path.display()))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            entry.file_name().to_string_lossy().hash(hasher);
            hash_read_only_path(&entry.path(), hasher)?;
        }
    } else {
        "file".hash(hasher);
        metadata.len().hash(hasher);
        fs::read(path)
            .with_context(|| format!("reading git-visible path {}", path.display()))?
            .hash(hasher);
    }
    Ok(())
}

fn classify_read_only_worktree_changes(
    before: &WorktreeStatusSnapshot,
    after: &WorktreeStatusSnapshot,
) -> ReadOnlyWorktreeWarningChangedPaths {
    let mut paths = BTreeSet::new();
    paths.extend(before.paths.keys().cloned());
    paths.extend(after.paths.keys().cloned());

    let mut changed = ReadOnlyWorktreeWarningChangedPaths::default();
    for path in paths {
        let before_kind = before.paths.get(&path).copied();
        let after_kind = after.paths.get(&path).copied();
        let before_fingerprint = before.fingerprints.get(&path);
        let after_fingerprint = after.fingerprints.get(&path);
        if before_kind == after_kind && before_fingerprint == after_fingerprint {
            continue;
        }
        changed.push(
            classify_read_only_path_change(before_kind, after_kind),
            path,
        );
    }
    changed.created.sort();
    changed.modified.sort();
    changed.deleted.sort();
    changed
}

fn classify_read_only_path_change(
    before: Option<ReadOnlyChangedPathKind>,
    after: Option<ReadOnlyChangedPathKind>,
) -> ReadOnlyChangedPathKind {
    match (before, after) {
        (None, Some(ReadOnlyChangedPathKind::Created)) => ReadOnlyChangedPathKind::Created,
        (None, Some(ReadOnlyChangedPathKind::Deleted)) => ReadOnlyChangedPathKind::Deleted,
        (Some(ReadOnlyChangedPathKind::Created), None) => ReadOnlyChangedPathKind::Deleted,
        (_, Some(ReadOnlyChangedPathKind::Deleted)) => ReadOnlyChangedPathKind::Deleted,
        _ => ReadOnlyChangedPathKind::Modified,
    }
}

fn read_only_worktree_snapshot(
    step: &Step,
    cwd: &Utf8Path,
) -> Result<Option<ReadOnlyWorktreeGuard>> {
    if step.mode == StepMode::Mutating {
        Ok(None)
    } else {
        ReadOnlyWorktreeGuard::capture(cwd).map(Some)
    }
}

fn git_command_output_text(output: &crate::git::GitCommandOutput) -> String {
    let mut text = String::new();
    if let Some(code) = output.status_code {
        let _ = writeln!(text, "status: {code}");
    } else {
        text.push_str("status: unknown\n");
    }
    if !output.stdout.is_empty() {
        text.push_str("\nstdout:\n");
        let stdout = redact_secrets(&output.stdout);
        text.push_str(&stdout);
        if !output.stdout.ends_with('\n') {
            text.push('\n');
        }
    }
    if !output.stderr.is_empty() {
        text.push_str("\nstderr:\n");
        let stderr = redact_secrets(&output.stderr);
        text.push_str(&stderr);
        if !output.stderr.ends_with('\n') {
            text.push('\n');
        }
    }
    text
}

#[derive(Default)]
struct RateLimitAggregation {
    active: BTreeMap<u32, std::time::Instant>,
    last_emitted: Option<std::time::Instant>,
}

impl RateLimitAggregation {
    fn emit_if_changed(&mut self, control: &TaskControl) {
        let aggregated = self.active.values().min().copied();
        if self.last_emitted == aggregated {
            return;
        }
        self.last_emitted = aggregated;
        forward_harness_event(
            control,
            HarnessStreamEvent::RateLimit {
                step_id: "plan".to_owned(),
                started_at: aggregated,
            },
        );
    }
}

/// Coordinates the concurrent Plan auxiliary requests (difficulty
/// classification and automatic labeling) inside `finish_plan`.
///
/// All in-process `TaskMetadata`, `harness-invocations.json`
/// read-modify-write cycles, shared read-only worktree inspections, and
/// aggregated live rate-limit transitions go through this coordinator so
/// parallel branches never race on `invocation_index` allocation,
/// `.git/index.lock`, audit/metadata writes, or rate-limit banner order.
/// Coordinator locks are plain `Mutex`es that are never held across `.await`.
pub(super) struct PlanAuxiliaryCoordinator {
    metadata: std::sync::Mutex<TaskMetadata>,
    rate_limits: std::sync::Mutex<RateLimitAggregation>,
    read_only_check_lock: std::sync::Mutex<()>,
    pub(super) sibling_cancel: CancellationToken,
}

impl PlanAuxiliaryCoordinator {
    pub(super) fn new(metadata: TaskMetadata, sibling_cancel: CancellationToken) -> Self {
        Self {
            metadata: std::sync::Mutex::new(metadata),
            rate_limits: std::sync::Mutex::new(RateLimitAggregation::default()),
            read_only_check_lock: std::sync::Mutex::new(()),
            sibling_cancel,
        }
    }

    pub(super) fn with_metadata<R>(
        &self,
        update: impl FnOnce(&mut TaskMetadata) -> Result<R>,
    ) -> Result<R> {
        let mut metadata = self.metadata.lock().expect("plan auxiliary metadata lock");
        update(&mut metadata)
    }

    pub(super) fn into_metadata(self) -> TaskMetadata {
        self.metadata
            .into_inner()
            .expect("plan auxiliary metadata lock")
    }

    pub(super) fn trigger_hard_stop(&self) {
        self.sibling_cancel.cancel();
    }

    /// Detects a read-only worktree violation under a lock so concurrent
    /// branches never run overlapping `git status` commands against the same
    /// worktree. Recording and baseline restore happen once in `finish_plan`
    /// after both branches settle.
    pub(super) fn detect_read_only_violation(
        &self,
        guard: &Option<ReadOnlyWorktreeGuard>,
        step: &Step,
        attempt: u32,
        label: &str,
    ) -> Result<Option<ReadOnlyWorktreeWarning>> {
        if step.allow_read_only_mutations {
            return Ok(None);
        }
        let Some(guard) = guard else {
            return Ok(None);
        };
        let _lock = self
            .read_only_check_lock
            .lock()
            .expect("plan auxiliary read-only check lock");
        guard.detect_warning(label, &step.id, attempt)
    }

    pub(super) fn record_rate_limit(
        &self,
        invocation_index: u32,
        started_at: Option<std::time::Instant>,
        control: &TaskControl,
    ) {
        let mut state = self
            .rate_limits
            .lock()
            .expect("plan auxiliary rate-limit lock");
        match started_at {
            Some(started_at) => {
                state.active.insert(invocation_index, started_at);
            }
            None => {
                state.active.remove(&invocation_index);
            }
        }
        state.emit_if_changed(control);
    }

    pub(super) fn clear_rate_limit(&self, invocation_index: u32, control: &TaskControl) {
        let mut state = self
            .rate_limits
            .lock()
            .expect("plan auxiliary rate-limit lock");
        state.active.remove(&invocation_index);
        state.emit_if_changed(control);
    }

    pub(super) fn flush_rate_limits(&self, control: &TaskControl) {
        let mut state = self
            .rate_limits
            .lock()
            .expect("plan auxiliary rate-limit lock");
        state.active.clear();
        state.emit_if_changed(control);
    }
}

enum AuditedMetadataSink<'a> {
    Direct(&'a mut TaskMetadata),
    Coordinated {
        coordinator: &'a PlanAuxiliaryCoordinator,
        skip_preflight_rate_limit: bool,
    },
}

impl<'a> AuditedMetadataSink<'a> {
    fn with_metadata<R>(
        &mut self,
        update: impl FnOnce(&mut TaskMetadata) -> Result<R>,
    ) -> Result<R> {
        match self {
            Self::Direct(metadata) => update(metadata),
            Self::Coordinated { coordinator, .. } => coordinator.with_metadata(update),
        }
    }

    fn coordinator(&self) -> Option<&'a PlanAuxiliaryCoordinator> {
        match self {
            Self::Direct(_) => None,
            Self::Coordinated { coordinator, .. } => Some(*coordinator),
        }
    }
}

/// Terminal outcome of one concurrent Plan auxiliary branch. Advisory
/// failures degrade to `Done` with a warning; hard stops are reported here
/// so `finish_plan` can apply them once, after both branches settle.
pub(super) enum BranchOutcome {
    Done {
        warning: Option<String>,
    },
    ExternalCancelled,
    CancelledBySibling,
    ReadOnlyViolation(ReadOnlyWorktreeWarning),
    RateLimit {
        harness: HarnessKind,
        details: ProviderRateLimitDetails,
    },
    Fatal(anyhow::Error),
}

/// Structured mid-turn rate-limit outcome from a coordinated auxiliary
/// request. Carrying the details (instead of stopping the step in place)
/// lets `finish_plan` cancel the sibling, await both branches, and then
/// call `stop_step_for_provider_rate_limit` exactly once.
#[derive(Debug)]
pub(super) struct CoordinatedRateLimitStop {
    pub(super) harness: HarnessKind,
    pub(super) details: ProviderRateLimitDetails,
}

impl std::fmt::Display for CoordinatedRateLimitStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.details.stop_message())
    }
}

impl std::error::Error for CoordinatedRateLimitStop {}

fn begin_harness_invocation_audit(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    request: &HarnessRequest,
) -> Result<u32> {
    if request.step_id == parent_step_id {
        metadata.step_mut(parent_step_id)?.harness = Some(request.harness);
    }
    // Publish the marker before the first Claude history file. An interrupted
    // write between the audit and its summary must leave a readable task.
    if request.harness == HarnessKind::Claude && !metadata.claude_acp_backed {
        metadata.claude_acp_backed = true;
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
    }
    metadata.acp_backed |= request.harness.requires_acp_marker();
    let mut invocations = store.read_harness_invocations(parent_step_id)?;
    let invocation_index = invocations
        .last()
        .map(|invocation| invocation.invocation_index.saturating_add(1))
        .unwrap_or(1);
    let attempt = if request.execution.control.attempt > 0 {
        request.execution.control.attempt
    } else {
        metadata
            .step(parent_step_id)
            .map(|step| step.attempts.max(1))
            .unwrap_or_default()
    };
    let selection = metadata
        .latest_step_execution(parent_step_id)
        .and_then(|exec| {
            let mut selection = request.execution.output.selection.as_deref()?.clone();
            selection.step = request.step_id.clone();
            selection.model = request.options.model.clone();
            selection.effort = requested_effort_for_audit(request);
            if matches!(
                crate::artifacts::configuration_id(parent_step_id),
                "implement" | "review"
            ) && request.step_id == parent_step_id
            {
                selection.plan = metadata.latest_step_execution("plan").map(|p| p.sequence);
                selection.difficulty = difficulty::current(metadata);
                selection.rework = exec.review_effort.clone();
                if selection.rework.is_some() {
                    selection.effort_origin = crate::artifacts::SelectionOrigin::Rework;
                }
            }
            Some(Box::new(crate::artifacts::ModelRequest {
                owner: exec.sequence,
                index: invocation_index,
                selection,
                status: HarnessInvocationStatus::Running,
                evidence: None,
            }))
        });
    let audit = HarnessInvocationAudit {
        selection,
        step_id: request.step_id.clone(),
        invocation_index,
        attempt,
        harness: request.harness,
        role: request.harness_role,
        mode: request.mode,
        cwd: request.cwd.clone(),
        requested_model: request.options.model.clone(),
        requested_effort: requested_effort_for_audit(request),
        requested_service_tier: requested_service_tier_for_audit(request),
        requested_sandbox: requested_sandbox_for_audit(request),
        requested_approval: requested_approval_for_audit(request),
        image_attachments: request.image_attachments.clone(),
        started_at: OffsetDateTime::now_utc(),
        completed_at: None,
        status: HarnessInvocationStatus::Running,
        error: None,
        actual: None,
        usage: StepUsageMetrics::default(),
        request_usage: Vec::new(),
        idle_recoveries: 0,
        idle_recovery_notes: Vec::new(),
    };
    if request.step_id == difficulty::INVOCATION {
        difficulty::start(store, metadata, invocation_index)?;
    }
    if request.step_id == labeling::INVOCATION {
        labeling::start(store, metadata, invocation_index)?;
    }
    invocations.push(audit.clone());
    persist_harness_invocation_audit(store, metadata, parent_step_id, &invocations, &audit)?;
    Ok(invocation_index)
}

fn finish_harness_invocation_audit(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    invocation_index: u32,
    finish: HarnessInvocationAuditFinish,
) -> Result<()> {
    let mut invocations = store.read_harness_invocations(parent_step_id)?;
    let completed_at = OffsetDateTime::now_utc();
    let audit = {
        let invocation = invocations
            .iter_mut()
            .find(|invocation| invocation.invocation_index == invocation_index)
            .ok_or_else(|| {
                anyhow!(
                    "harness invocation audit record {invocation_index} was not found for step '{parent_step_id}'"
                )
            })?;
        invocation.status = finish.status;
        if let Some(request) = &mut invocation.selection {
            request.status = finish.status;
        }
        invocation.completed_at = Some(completed_at);
        invocation.error = finish.error;
        invocation.actual = finish.actual.filter(|actual| !actual.is_empty());
        if let Some(usage) = finish.usage.filter(|usage| !usage.is_empty()) {
            invocation.usage = usage;
        }
        if let Some(request_usage) = finish.request_usage.filter(|usage| !usage.is_empty()) {
            invocation.request_usage = request_usage;
        }
        invocation.idle_recoveries = finish.idle_recovery_notes.len() as u32;
        invocation.idle_recovery_notes = finish.idle_recovery_notes;
        invocation.clone()
    };
    persist_harness_invocation_audit(store, metadata, parent_step_id, &invocations, &audit)
}

fn update_harness_invocation_audit_usage(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    invocation_index: u32,
    usage: StepUsageMetrics,
    request_usage: Vec<crate::artifacts::RequestUsageRecord>,
) -> Result<()> {
    if usage.is_empty() && request_usage.is_empty() {
        return Ok(());
    }
    let mut invocations = store.read_harness_invocations(parent_step_id)?;
    let audit = {
        let invocation = invocations
            .iter_mut()
            .find(|invocation| invocation.invocation_index == invocation_index)
            .ok_or_else(|| {
                anyhow!(
                    "harness invocation audit record {invocation_index} was not found for step '{parent_step_id}'"
                )
            })?;
        invocation.usage = usage;
        invocation.request_usage = request_usage;
        invocation.clone()
    };
    persist_harness_invocation_audit(store, metadata, parent_step_id, &invocations, &audit)
}

fn register_live_acp_usage(
    control: &TaskControl,
    metadata: &TaskMetadata,
    parent_step_id: &str,
    invocation_index: u32,
    request: &mut HarnessRequest,
) -> Option<crate::acp::live_usage::LiveRegistration> {
    let store = control.live_acp_usage.as_ref()?;
    if !request.harness.is_acp() {
        return None;
    }
    let key = crate::acp::live_usage::InvocationKey {
        task: metadata.id,
        step: parent_step_id.to_owned(),
        execution: metadata.latest_step_execution(parent_step_id)?.sequence,
        invocation: invocation_index,
    };
    let registration = store.register_with_provider(
        key,
        crate::acp::provider::Provider::from_harness(request.harness),
        request.options.model.clone(),
    );
    request.execution.output.live_acp_usage = Some(registration.handle.clone());
    Some(registration)
}

fn track_acp_usage_persistence(request: &mut HarnessRequest) -> Option<watch::Sender<()>> {
    request.harness.is_acp().then(|| {
        let (sender, receiver) = watch::channel(());
        request.execution.output.usage_persisted = Some(receiver);
        sender
    })
}

#[allow(clippy::too_many_arguments)]
fn record_harness_usage_event_for_invocation(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    invocation_step_id: &str,
    invocation_index: u32,
    event: &HarnessStreamEvent,
    usage_persisted: Option<&watch::Sender<()>>,
    event_batcher: &mut HarnessStreamBatcher,
) -> Result<bool> {
    let HarnessStreamEvent::Usage {
        step_id,
        usage,
        request_usage,
    } = event
    else {
        return Ok(false);
    };
    if step_id == invocation_step_id {
        if let Some(sender) = usage_persisted {
            event_batcher.clear_pending_usage();
            update_harness_invocation_audit_usage(
                store,
                metadata,
                parent_step_id,
                invocation_index,
                *usage,
                request_usage.clone(),
            )?;
            sender.send_replace(());
        } else {
            event_batcher.queue_usage(
                parent_step_id,
                invocation_index,
                *usage,
                request_usage.clone(),
            );
        }
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn record_harness_invocation_event(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    invocation_step_id: &str,
    invocation_index: u32,
    transcript_step_id: &str,
    transcript_attempt: u32,
    control: &TaskControl,
    usage_persisted: Option<&watch::Sender<()>>,
    mut event: HarnessStreamEvent,
    stream_capture: &mut TranscriptStreamCapture,
    stream_formatter: &mut CodexJsonlDisplayFormatter,
    event_batcher: &mut HarnessStreamBatcher,
    coordinator: Option<&PlanAuxiliaryCoordinator>,
) -> Result<()> {
    if let HarnessStreamEvent::Selection { step_id, evidence } = event {
        if step_id == invocation_step_id {
            let mut audits = store.read_harness_invocations(parent_step_id)?;
            if let Some(audit) = audits.iter_mut().find(|a| {
                a.invocation_index == invocation_index
                    && a.step_id == step_id
                    && a.status == HarnessInvocationStatus::Running
            }) && let Some(request) = audit.selection.as_mut()
                && metadata
                    .latest_step_execution(parent_step_id)
                    .is_some_and(|e| e.sequence == request.owner)
                && request.evidence.as_ref() != Some(&evidence)
            {
                request.evidence = Some((*evidence).clone());
                let latest = audit.clone();
                persist_harness_invocation_audit(
                    store,
                    metadata,
                    parent_step_id,
                    &audits,
                    &latest,
                )?;
                forward_harness_event(control, HarnessStreamEvent::Selection { step_id, evidence });
            }
        }
        return Ok(());
    }
    if let Some(phase) = match invocation_step_id {
        difficulty::INVOCATION => Some("classification"),
        labeling::INVOCATION => Some("labeling"),
        _ => None,
    } && matches!(
        event,
        HarnessStreamEvent::UserQuestion { .. } | HarnessStreamEvent::AutoAnsweredQuestion { .. }
    ) {
        return Err(
            difficulty::ProviderError(anyhow!("unexpected question during {phase}")).into(),
        );
    }
    if let HarnessStreamEvent::AutoAnsweredQuestion {
        question, answer, ..
    } = &event
    {
        // Keep earlier provider output ahead of the exchange in the transcript.
        flush_harness_event_formatter(
            store,
            control,
            transcript_step_id,
            transcript_attempt,
            stream_capture,
            stream_formatter,
            event_batcher,
        )?;
        flush_harness_event_batcher(
            store,
            control,
            transcript_step_id,
            transcript_attempt,
            stream_capture,
            event_batcher,
        )?;
        event_batcher.flush_pending_usage(store, metadata)?;
        record_auto_answered_question(
            store,
            parent_step_id,
            invocation_step_id != parent_step_id,
            Some(control),
            transcript_step_id,
            transcript_attempt,
            question,
            answer,
        )?;
        forward_harness_event(control, event);
        return Ok(());
    }
    // Auxiliary invocations (e.g. conflict resolution) belong to the live workflow step.
    if let HarnessStreamEvent::RateLimit { step_id, .. }
    | HarnessStreamEvent::Progress { step_id, .. } = &mut event
    {
        if step_id != invocation_step_id {
            return Ok(());
        }
        if invocation_step_id != parent_step_id {
            parent_step_id.clone_into(step_id);
        }
    }
    if matches!(&event, HarnessStreamEvent::RateLimit { .. }) {
        event_batcher.flush_pending_usage(store, metadata)?;
    }
    if record_harness_usage_event_for_invocation(
        store,
        metadata,
        parent_step_id,
        invocation_step_id,
        invocation_index,
        &event,
        usage_persisted,
        event_batcher,
    )? {
        return Ok(());
    }
    if crate::harness_adapters::is_isolated_plan_auxiliary_invocation(invocation_step_id) {
        match event {
            // Isolated Plan auxiliary invocations must not clobber Plan's own
            // live progress snapshot or main stdout/stderr stream.
            HarnessStreamEvent::Progress { .. }
            | HarnessStreamEvent::Stdout { .. }
            | HarnessStreamEvent::Stderr { .. } => return Ok(()),
            HarnessStreamEvent::RateLimit { started_at, .. } if coordinator.is_some() => {
                if let Some(coordinator) = coordinator {
                    coordinator.record_rate_limit(invocation_index, started_at, control);
                }
                return Ok(());
            }
            HarnessStreamEvent::SemanticTranscript { event, .. } => {
                let execution = metadata
                    .latest_step_execution("plan")
                    .context("missing Plan")?;
                let matches_kind = |request: crate::artifacts::TranscriptRequest| {
                    if invocation_step_id == labeling::INVOCATION {
                        matches!(
                            request,
                            crate::artifacts::TranscriptRequest::Labeling { .. }
                        )
                    } else {
                        matches!(
                            request,
                            crate::artifacts::TranscriptRequest::Classification { .. }
                        )
                    }
                };
                let invocation_of = |request: crate::artifacts::TranscriptRequest| match request {
                    crate::artifacts::TranscriptRequest::Classification { invocation, .. }
                    | crate::artifacts::TranscriptRequest::Labeling { invocation } => {
                        Some(invocation)
                    }
                    crate::artifacts::TranscriptRequest::Explain { .. }
                    | crate::artifacts::TranscriptRequest::UiPreview { .. } => None,
                };
                let request = execution
                    .transcripts
                    .iter()
                    .rev()
                    .find(|t| {
                        matches_kind(t.request)
                            && invocation_of(t.request) == Some(invocation_index)
                    })
                    .or_else(|| {
                        execution.transcripts.iter().rev().find(|t| {
                            matches_kind(t.request)
                                && t.status == crate::artifacts::TranscriptStatus::Running
                        })
                    })
                    .map(|t| t.request)
                    .unwrap_or_else(|| {
                        if invocation_step_id == labeling::INVOCATION {
                            crate::artifacts::TranscriptRequest::labeling(invocation_index)
                        } else {
                            crate::artifacts::TranscriptRequest::classification(invocation_index)
                        }
                    });
                stream_capture.auxiliary_activity(store, execution, request, event)?;
                return Ok(());
            }
            _ => {}
        }
    }
    record_and_forward_harness_event(
        store,
        control,
        transcript_step_id,
        transcript_attempt,
        event,
        stream_capture,
        stream_formatter,
        event_batcher,
    )
}

struct HarnessInvocationAuditFinish {
    status: HarnessInvocationStatus,
    actual: Option<HarnessInvocationActual>,
    usage: Option<StepUsageMetrics>,
    request_usage: Option<Vec<crate::artifacts::RequestUsageRecord>>,
    error: Option<String>,
    idle_recovery_notes: Vec<String>,
}

fn finish_harness_invocation_audit_for_result(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    invocation_index: u32,
    result: &Result<HarnessResponse>,
    approval: &watch::Receiver<Option<crate::harness_adapters::approval::Resolution>>,
    idle_recovery_notes: Vec<String>,
) -> Result<()> {
    match result {
        Ok(response) => {
            let status = if response.user_question.is_some() {
                HarnessInvocationStatus::WaitingForUser
            } else {
                HarnessInvocationStatus::Completed
            };
            finish_harness_invocation_audit(
                store,
                metadata,
                parent_step_id,
                invocation_index,
                HarnessInvocationAuditFinish {
                    status,
                    actual: response.actual_invocation.clone(),
                    usage: Some(response.usage),
                    request_usage: Some(response.request_usage.clone()),
                    error: None,
                    idle_recovery_notes,
                },
            )
        }
        Err(error) => finish_harness_invocation_audit(
            store,
            metadata,
            parent_step_id,
            invocation_index,
            HarnessInvocationAuditFinish {
                status: HarnessInvocationStatus::Failed,
                actual: approval
                    .borrow()
                    .clone()
                    .map(|approval| HarnessInvocationActual {
                        approval: Some(approval),
                        ..Default::default()
                    }),
                usage: None,
                request_usage: None,
                error: Some(format!("{error:#}")),
                idle_recovery_notes,
            },
        ),
    }
}

fn persist_harness_invocation_audit(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    invocations: &[HarnessInvocationAudit],
    latest: &HarnessInvocationAudit,
) -> Result<()> {
    let path = store.write_harness_invocations(parent_step_id, invocations)?;
    if let Some(request) = latest.selection.as_deref()
        && let Some(exec) = metadata
            .step_executions
            .iter_mut()
            .find(|e| e.sequence == request.owner)
    {
        if let Some(previous) = exec.requests.iter_mut().find(|r| r.index == request.index) {
            previous.clone_from(request);
        } else {
            exec.requests.push(request.clone());
        }
    }
    if latest.step_id == parent_step_id
        && latest.mode == StepMode::Mutating
        && let Some(exec) = metadata
            .step_executions
            .iter_mut()
            .rev()
            .find(|e| e.step_id == parent_step_id)
    {
        exec.invocation = Some(Box::new(latest.into()));
    }
    metadata.ensure_step_auxiliary_artifact(
        parent_step_id,
        "harness-invocations.json",
        path,
        StepAuxiliaryArtifactKind::HarnessInvocation,
    )?;
    metadata.update_step(parent_step_id, |step| {
        // Keep the primary step session visible while accounting for auxiliary requests.
        if latest.role != Some(HarnessRole::Fast)
            && latest.role != Some(HarnessRole::UiPreview)
            && !crate::harness_adapters::is_isolated_plan_auxiliary_invocation(&latest.step_id)
        {
            step.latest_harness_invocation = Some(latest.into());
        }
        step.usage = aggregate_step_usage(invocations);
        step.request_usage = invocations
            .iter()
            .flat_map(|invocation| invocation.request_usage.iter().cloned())
            .collect();
    })?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn aggregate_step_usage(invocations: &[HarnessInvocationAudit]) -> StepUsageMetrics {
    let mut usage = StepUsageMetrics::default();
    for invocation in invocations {
        usage.saturating_add_assign(invocation.usage);
    }
    usage
}

fn requested_effort_for_audit(request: &HarnessRequest) -> Option<String> {
    if request.harness.real_kind() == HarnessKind::Codex {
        Some(request.codex_effort().to_owned())
    } else {
        request.options.effort.clone()
    }
}

fn requested_service_tier_for_audit(request: &HarnessRequest) -> Option<String> {
    (request.harness.real_kind() == HarnessKind::Codex)
        .then(|| request.options.codex_speed().requested_label().to_owned())
}

fn requested_sandbox_for_audit(request: &HarnessRequest) -> Option<String> {
    if request.harness.real_kind() == HarnessKind::Codex {
        Some(request.codex_sandbox_cli_value().to_owned())
    } else {
        request
            .options
            .codex_sandbox
            .map(|sandbox| sandbox.cli_value().to_owned())
    }
}

fn requested_approval_for_audit(request: &HarnessRequest) -> Option<String> {
    if request.harness.real_kind() == HarnessKind::Codex {
        Some(request.codex_approval_policy().config_value().to_owned())
    } else {
        request
            .options
            .approval_policy
            .map(|approval| approval.config_value().to_owned())
    }
}

// Launch manifests can predate a checkpoint submission. Always take
// task-scoped review settings from the locked metadata.
fn restore_saved_run_settings(run_options: &mut TaskOptions, metadata: &TaskMetadata) {
    if let Some(saved) = normalized_saved_options(metadata) {
        run_options.restore_launch_options(saved);
    } else {
        run_options.repair_models.clear();
    }
    run_options.restore_review_settings(metadata);
    run_options.diagnostic = crate::diagnostic::origin(metadata);
    run_options.explain_diagnostic = metadata
        .runtime_options
        .as_ref()
        .is_some_and(TaskOptions::uses_explain);
}

fn persist_runtime_options_snapshot(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    options: &TaskOptions,
) -> Result<()> {
    if metadata.runtime_options.as_ref() == Some(options) {
        return Ok(());
    }
    metadata.runtime_options = Some(options.clone());
    metadata.touch();
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

/// Update any existing `UiPreview` auxiliary transcript on the latest
/// execution in place (or insert one) so `"ui-preview.md"` is never
/// duplicated across resumes of the same execution.
fn upsert_git_ui_preview_transcript(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    invocation: u32,
    status: crate::artifacts::TranscriptStatus,
    text: &str,
) -> Result<()> {
    let request = crate::artifacts::TranscriptRequest::UiPreview {
        invocation: invocation.max(1),
    };
    let Some(execution) = metadata
        .step_executions
        .iter_mut()
        .rev()
        .find(|execution| execution.step_id == step_id)
    else {
        return Ok(());
    };
    if let Some(existing) = execution.transcripts.iter_mut().rev().find(|t| {
        matches!(
            t.request,
            crate::artifacts::TranscriptRequest::UiPreview { .. }
        )
    }) {
        existing.request = request;
        existing.status = status;
    } else {
        execution
            .transcripts
            .push(crate::artifacts::AuxiliaryTranscript { request, status });
    }
    let execution = execution.clone();
    let aux_text = if text.trim().is_empty() {
        "UI preview did not run to completion.\n".to_owned()
    } else {
        text.to_owned()
    };
    store.append_auxiliary_event(&execution, request, &TranscriptEvent::agent(aux_text))?;
    Ok(())
}

/// Whether the workflow `git` step should run an automatic PR UI
/// preview: enabled in frozen task options, PR-targeted delivery (same
/// rules as `enqueue_task_delivery_from_metadata`), and not a Plan
/// subtask child (only the integrated parent task delivers a PR).
pub(crate) fn should_run_pr_ui_preview_in_git_step(
    base: &Utf8Path,
    metadata: &TaskMetadata,
    options: &crate::task_options::TaskOptions,
) -> Result<bool> {
    if !options.pr_ui_preview {
        return Ok(false);
    }
    if metadata.parent_subtask.is_some() {
        return Ok(false);
    }
    if let Some(delivery) = metadata
        .git_delivery
        .map(crate::artifacts::TaskDeliveryOptions::normalized)
    {
        return Ok(delivery.pull_request);
    }
    Ok(metadata.tracker_source().is_some()
        && crate::connectors::default_code_host_pr_mode(base)?
            == Some(crate::github::GitHubPrMode::PullRequest))
}

impl TaskRunner {
    pub fn new(registry: WorkflowRegistry, adapters: HarnessAdapterMap) -> Self {
        Self {
            registry,
            adapters,
            rate_limit_reader: Arc::new(DefaultProviderRateLimitReader),
            tracker_clients: crate::connectors::TrackerClaimClients::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_tracker_clients(
        mut self,
        tracker_clients: crate::connectors::TrackerClaimClients,
    ) -> Self {
        self.tracker_clients = tracker_clients;
        self
    }

    #[cfg(test)]
    fn with_rate_limit_reader(
        mut self,
        rate_limit_reader: Arc<dyn ProviderRateLimitReader>,
    ) -> Self {
        self.rate_limit_reader = rate_limit_reader;
        self
    }

    #[cfg(test)]
    pub async fn start(
        &self,
        workflow_id: &str,
        input: WorkflowInput,
        jobs: usize,
    ) -> Result<TaskOutcome> {
        self.start_controlled(workflow_id, input, jobs, TaskControl::default())
            .await
    }

    #[cfg(test)]
    pub async fn start_controlled(
        &self,
        workflow_id: &str,
        input: WorkflowInput,
        jobs: usize,
        control: TaskControl,
    ) -> Result<TaskOutcome> {
        self.start_controlled_with_options(
            workflow_id,
            input,
            jobs,
            control,
            TaskOptions::default(),
        )
        .await
    }

    pub async fn start_controlled_with_options(
        &self,
        workflow_id: &str,
        input: WorkflowInput,
        jobs: usize,
        control: TaskControl,
        options: TaskOptions,
    ) -> Result<TaskOutcome> {
        let workflow = self.registry.require(workflow_id)?;
        let graph = workflow.graph(&input)?;
        let target = normalize_existing_dir(&input.target, "target")?;
        let repo = prepare_target(&target)?;
        let repo_root = repo.root.clone();
        let settings = load_graph_execution_settings(&repo.root, &repo.root)?;

        let mut metadata = TaskMetadata::new(
            workflow_id,
            target.clone(),
            Some(input),
            TaskKind::Workflow,
            jobs.max(1),
        );
        capture_prompt_snapshot(&mut metadata, &graph)?;
        let options = settings.snapshot_options(options, &mut metadata, &graph)?;
        validate_task_dependencies(&repo_root, &target, metadata.id, &metadata.depends_on)?;
        metadata.steps = initial_steps(&graph);
        metadata.graph = Some(graph.clone());
        reconcile_pinned_skill_sources(
            Some(&target),
            &graph,
            &options.with_diagram(&metadata.workflow_id, Some(&settings.diagram)),
            &settings.harness_config,
            &settings.model_catalog,
            &mut metadata,
            None,
        )?;

        let store = ArtifactStore::create(&repo_root, &metadata)?;
        let _execution_lock = store.acquire_execution_lock()?;
        retain_workflow_input_image_attachments(&store, &mut metadata)?;

        let metadata =
            wait_for_run_dependencies(&repo_root, &store, metadata, TaskStatus::Backlog, &control)
                .await?;
        if matches!(metadata.status, TaskStatus::Blocked | TaskStatus::Stopped) {
            return run_outcome_from_base(&repo_root, &metadata);
        }
        crate::checkout_gate::admit(&store, &metadata, &control)?;
        let metadata = self
            .execute_graph(
                graph,
                store,
                metadata,
                repo,
                control,
                GraphExecutionOptions {
                    storage_base: settings.storage_base,
                    fix_only: false,
                    retry_step: None,
                    recover_original_patch_step: None,
                    run_options: options,
                    harness_config: settings.harness_config,
                    catalog_root: settings.catalog_root,
                    model_catalog: settings.model_catalog,
                    worktrees: settings.worktrees,
                    project_environment: ProjectCommandEnvironment::default(),
                    codex_process_owner: None,
                    label_definitions: settings.label_definitions,
                },
            )
            .await?;
        let metadata = finalize_completed_task_delivery(&repo_root, metadata)?;
        run_outcome_from_base(&repo_root, &metadata)
    }

    #[cfg(test)]
    pub fn prepare_start_with_options(
        &self,
        workflow_id: &str,
        input: WorkflowInput,
        jobs: usize,
        options: TaskOptions,
    ) -> Result<TaskOutcome> {
        self.prepare_start_with_storage_base(workflow_id, input, jobs, options, None)
    }

    pub fn create_pending_with_options(
        &self,
        workflow_id: &str,
        input: WorkflowInput,
        jobs: usize,
        options: TaskOptions,
    ) -> Result<TaskOutcome> {
        let workflow = self.registry.require(workflow_id)?;
        let graph = workflow.graph(&input)?;
        let target = normalize_existing_dir(&input.target, "target")?;
        let repo = prepare_target(&target)?;
        let settings = load_graph_execution_settings(&repo.root, &repo.root)?;

        let mut metadata = TaskMetadata::new(
            workflow_id,
            target.clone(),
            Some(input),
            TaskKind::Workflow,
            jobs.max(1),
        );
        capture_prompt_snapshot(&mut metadata, &graph)?;
        let options = settings.snapshot_options(options, &mut metadata, &graph)?;
        validate_task_dependencies(&repo.root, &target, metadata.id, &metadata.depends_on)?;
        metadata.steps = initial_steps(&graph);
        metadata.graph = Some(graph.clone());
        reconcile_pinned_skill_sources(
            Some(&target),
            &graph,
            &options.with_diagram(&metadata.workflow_id, Some(&settings.diagram)),
            &settings.harness_config,
            &settings.model_catalog,
            &mut metadata,
            None,
        )?;
        metadata.set_status(TaskStatus::Backlog);

        let store = ArtifactStore::create(&repo.root, &metadata)?;
        retain_workflow_input_image_attachments(&store, &mut metadata)?;
        Ok(TaskOutcome::from_store(&store, &metadata))
    }

    #[cfg(test)]
    pub fn prepare_subtask_group(
        &self,
        title: impl Into<String>,
        target: Utf8PathBuf,
        children: Vec<SubtaskSpec>,
    ) -> Result<PreparedSubtaskGroup> {
        self.prepare_subtask_group_with_mode(
            title,
            target,
            children,
            SubtaskGroupExecutionMode::Serial,
        )
    }

    #[cfg(test)]
    fn prepare_subtask_group_with_mode(
        &self,
        title: impl Into<String>,
        target: Utf8PathBuf,
        children: Vec<SubtaskSpec>,
        execution_mode: SubtaskGroupExecutionMode,
    ) -> Result<PreparedSubtaskGroup> {
        if children.is_empty() {
            bail!("subtask group must contain at least one child task");
        }
        let parallel = matches!(execution_mode, SubtaskGroupExecutionMode::Parallel);
        let title = title.into();
        let target = normalize_existing_dir(&target, "target")?;
        let repo = prepare_target(&target)?;
        let storage_base = repo.root.clone();

        for child in &children {
            let child_target = normalize_existing_dir(&child.input.target, "child target")?;
            if child_target != target {
                bail!(
                    "subtask '{}' targets '{}', not parent target '{}'",
                    child.title,
                    child_target,
                    target
                );
            }
        }

        let parent_git_delivery = children
            .first()
            .and_then(|child| child.options.git_delivery().copied());
        let mut parent_metadata = TaskMetadata::new(
            "__subtask_group",
            target.clone(),
            None,
            TaskKind::SubtaskGroup {
                title: title.clone(),
            },
            1,
        );
        parent_metadata.subtasks = Some(TaskSubtasks {
            workflow: None,
            parallel,
            children: Vec::new(),
        });
        parent_metadata.git_delivery = parent_git_delivery;
        parent_metadata.set_status(TaskStatus::Queued);
        let parent_store = ArtifactStore::create(&storage_base, &parent_metadata)?;

        let total = children.len();
        let mut previous_sibling_id = None;
        let mut child_outcomes = Vec::with_capacity(total);
        let mut child_refs = Vec::with_capacity(total);
        for (offset, child) in children.into_iter().enumerate() {
            let index = offset + 1;
            let mut depends_on = child.options.depends_on().to_vec();
            if !parallel
                && let Some(previous_sibling_id) = previous_sibling_id
                && !depends_on.contains(&previous_sibling_id)
            {
                depends_on.push(previous_sibling_id);
            }
            let options = child.options.clone().with_depends_on(depends_on);
            let outcome = self.prepare_start_with_storage_base(
                &child.workflow_id,
                child.input,
                child.jobs,
                options,
                Some(&storage_base),
            )?;
            let child_store = ArtifactStore::find_from(&storage_base, outcome.task_id)?;
            let mut child_metadata = child_store.read_metadata()?;
            child_metadata.parent_subtask = Some(TaskParentSubtask {
                workflow: None,
                parent_task_id: parent_metadata.id,
                index,
                total,
                title: child.title.clone(),
                previous_sibling_id: (!parallel).then_some(previous_sibling_id).flatten(),
            });
            crate::artifacts::write_atomic_bytes(child_store.inherited_patch_path(), b"")?;
            child_metadata.touch();
            child_store.write_runtime_metadata_preserving_user_fields(&mut child_metadata)?;
            child_refs.push(TaskSubtaskRef {
                task_id: outcome.task_id,
                index,
                title: child.title,
            });
            previous_sibling_id = Some(outcome.task_id);
            child_outcomes.push(outcome);
        }

        parent_metadata.subtasks = Some(TaskSubtasks {
            workflow: None,
            parallel,
            children: child_refs,
        });
        parent_metadata.set_status(
            aggregate_subtask_group_status(&storage_base, parent_metadata.subtasks.as_ref())?
                .unwrap_or(TaskStatus::Completed),
        );
        parent_store.write_runtime_metadata_preserving_user_fields(&mut parent_metadata)?;

        Ok(PreparedSubtaskGroup {})
    }

    pub(crate) fn prepare_start_with_storage_base(
        &self,
        workflow_id: &str,
        input: WorkflowInput,
        jobs: usize,
        options: TaskOptions,
        storage_base: Option<&Utf8Path>,
    ) -> Result<TaskOutcome> {
        let (storage_base, mut metadata, _) =
            self.prepare_metadata(workflow_id, input, jobs, options, storage_base)?;
        let store = ArtifactStore::create(&storage_base, &metadata)?;
        retain_workflow_input_image_attachments(&store, &mut metadata)?;
        set_initial_dependency_status(&storage_base, &store, &mut metadata)?;
        let mut outcome = TaskOutcome::from_store(&store, &metadata);
        outcome.task_dir = store.root().to_path_buf();
        Ok(outcome)
    }

    fn prepare_metadata(
        &self,
        workflow_id: &str,
        input: WorkflowInput,
        jobs: usize,
        options: TaskOptions,
        storage_base: Option<&Utf8Path>,
    ) -> Result<(
        Utf8PathBuf,
        TaskMetadata,
        Vec<crate::runtime_config::PromptLabelDefinition>,
    )> {
        let workflow = self.registry.require(workflow_id)?;
        let graph = workflow.graph(&input)?;
        let target = normalize_existing_dir(&input.target, "target")?;
        let repo = prepare_target(&target)?;
        let storage_base = match storage_base {
            Some(base) => normalize_existing_dir(base, "storage base")?,
            None => repo.root.clone(),
        };
        let settings = load_graph_execution_settings(&repo.root, &storage_base)?;

        let mut metadata = TaskMetadata::new(
            workflow_id,
            target.clone(),
            Some(input),
            TaskKind::Workflow,
            jobs.max(1),
        );
        capture_prompt_snapshot(&mut metadata, &graph)?;
        let options = settings.snapshot_options(options, &mut metadata, &graph)?;
        validate_task_dependencies(&storage_base, &target, metadata.id, &metadata.depends_on)?;
        metadata.steps = initial_steps(&graph);
        metadata.graph = Some(graph.clone());
        reconcile_pinned_skill_sources(
            Some(&target),
            &graph,
            &options.with_diagram(&metadata.workflow_id, Some(&settings.diagram)),
            &settings.harness_config,
            &settings.model_catalog,
            &mut metadata,
            None,
        )?;
        metadata.set_status(TaskStatus::Queued);

        Ok((storage_base, metadata, settings.label_definitions))
    }

    pub(crate) fn prepare_interactive_plan(
        &self,
        base: &Utf8Path,
        input: WorkflowInput,
        options: TaskOptions,
        import: InteractivePlan,
    ) -> Result<Uuid> {
        use crate::artifacts::{task_root, write_atomic_bytes, write_atomic_text};
        use crate::launch_manifest::{TuiLaunchManifest, write_tui_launch_manifest};
        let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
        anyhow::ensure!(
            !input.user_prompt.trim().is_empty()
                && !import.plan.trim().is_empty()
                && input.image_attachments.is_empty(),
            "Incomplete interactive plan"
        );
        let transcript = crate::artifacts::decode_transcript_events(&import.transcript)?
            .filter(|events| !events.is_empty())
            .context("Missing planning transcript")?;
        let (base, mut metadata, label_definitions) =
            self.prepare_metadata(workflow, input.clone(), 1, options.clone(), Some(base))?;
        let id = metadata.id;
        GitRepo::head_sha_at(&metadata.target)?;
        let destination = task_root(&base, id);
        crate::path_containment::ContainmentRoots::from_existing_dirs([(&*base, "workspace")])?
            .resolve_relative_or_missing(
                &base,
                destination.strip_prefix(&base)?,
                "interactive task",
            )?;
        let parent = destination.parent().context("Missing tasks directory")?;
        fs::create_dir_all(parent)?;
        // Publish the entire launch in one rename, including the restart manifest.
        let staging = tempfile::tempdir_in(parent)?;
        let staged = Utf8Path::from_path(staging.path()).context("Invalid staging path")?;
        metadata.step_mut("plan")?.attempts = 1;
        let sequence = metadata.record_step_execution_start("plan", 1, OffsetDateTime::now_utc());
        let requirement_options = metadata
            .runtime_options
            .clone()
            .unwrap_or_else(|| options.clone())
            .effective(&base, &metadata.workflow_id)?;
        let classify = metadata
            .graph
            .as_ref()
            .is_some_and(|graph| difficulty::required(&metadata, graph, &requirement_options));
        if classify {
            difficulty::set_progress(&mut metadata, crate::artifacts::PlanClassification::Pending)?;
        }
        let label = metadata.graph.as_ref().is_some_and(|graph| {
            labeling::required(
                &metadata,
                graph,
                &requirement_options,
                !label_definitions.is_empty(),
            )
        });
        if label {
            labeling::set_progress(&mut metadata, crate::artifacts::PlanLabeling::Pending)?;
        }
        let execution = metadata
            .step_executions
            .last_mut()
            .context("Missing Plan execution")?;
        execution.interactive_import = true;
        let dir = execution.execution_dir.clone();
        let root = task_root(staged, id).join(&dir);
        write_atomic_text(root.join("plan.md"), &import.plan)?;
        write_atomic_text(root.join("prompt.md"), &input.user_prompt)?;
        write_atomic_text(root.join("transcript.md"), &import.transcript)?;
        write_atomic_text(
            root.join("interactive-source.json"),
            &serde_json::to_string_pretty(&import.source)?,
        )?;
        metadata
            .add_step_execution_artifact_path(sequence, format!("{dir}/interactive-source.json"));
        for (name, bytes) in import.attachments {
            anyhow::ensure!(
                Utf8Path::new(&name).file_name() == Some(name.as_str())
                    && name.starts_with("attachment-")
                    && !name.contains(':'),
                "Invalid attachment name"
            );
            write_atomic_bytes(root.join(&name).as_std_path(), &bytes)?;
            metadata.add_step_execution_artifact_path(sequence, format!("{dir}/{name}"));
        }
        let store = ArtifactStore::create(staged, &metadata)?;
        crate::tui::image_history::ImageStore::execution(&store, "plan", sequence)?.import(
            &base,
            &import.source,
            &import.plan,
            &transcript,
        )?;
        let manifest = TuiLaunchManifest::start_workflow(workflow.to_owned(), input, 1, options)
            .with_prepared_minimum(staged, id)?;
        write_tui_launch_manifest(store.root(), &manifest)?;
        fs::rename(store.root(), destination)?;
        Ok(id)
    }

    pub(crate) fn prepare_existing_workflow_task(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        workflow_id: &str,
        input: WorkflowInput,
        jobs: usize,
        options: TaskOptions,
    ) -> Result<TaskOutcome> {
        let workflow = self.registry.require(workflow_id)?;
        let target = normalize_existing_dir(&input.target, "target")?;
        let storage_base = normalize_existing_dir(base, "storage base")?;
        let store = ArtifactStore::find_from(&storage_base, task_id)?;
        let mut metadata = store.read_metadata()?;
        anyhow::ensure!(
            !metadata.in_plan_group(),
            "Plan groups require their saved launch"
        );
        ensure_existing_workflow_task_can_be_prepared(&metadata)?;
        if metadata.graph.is_some() && metadata.prompt_snapshot.is_none() {
            bail!("prepared task lacks a frozen prompt snapshot");
        }
        let repo = prepare_target(&target)?;
        let settings = load_graph_execution_settings(&repo.root, &storage_base)?;
        let options = options_with_existing_workflow_metadata(options, &metadata);
        metadata.set_backlog_workflow(workflow_id);
        let graph = match metadata.graph.take() {
            Some(graph) => graph,
            None => workflow.graph(&input)?,
        };

        metadata.target = target;
        metadata.input = Some(input);
        metadata.kind = TaskKind::Workflow;
        metadata.jobs = jobs.max(1);
        capture_prompt_snapshot(&mut metadata, &graph)?;
        let options = settings.snapshot_options(options, &mut metadata, &graph)?;
        validate_task_dependencies(
            &storage_base,
            &metadata.target,
            metadata.id,
            &metadata.depends_on,
        )?;
        metadata.steps = initial_steps(&graph);
        metadata.step_executions.clear();
        metadata.graph = Some(graph.clone());
        let metadata_target = metadata.target.clone();
        reconcile_pinned_skill_sources(
            Some(&metadata_target),
            &graph,
            &options.with_diagram(&metadata.workflow_id, Some(&settings.diagram)),
            &settings.harness_config,
            &settings.model_catalog,
            &mut metadata,
            None,
        )?;
        metadata.set_status(TaskStatus::Queued);
        retain_workflow_input_image_attachments(&store, &mut metadata)?;
        store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
        set_initial_dependency_status(&storage_base, &store, &mut metadata)?;
        let mut outcome = TaskOutcome::from_store(&store, &metadata);
        outcome.task_dir = store.root().to_path_buf();
        Ok(outcome)
    }

    pub(crate) async fn start_prepared_with_options_locked_with_prerequisites(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
        run_options: TaskOptions,
        execution_lock: &TaskExecutionLock,
        prerequisites: &EffectivePrerequisites,
    ) -> Result<TaskOutcome> {
        self.start_prepared_with_options_locked_inner(
            base,
            task_id,
            control,
            run_options,
            execution_lock,
            Some(prerequisites),
        )
        .await
    }

    async fn start_prepared_with_options_locked_inner(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
        run_options: TaskOptions,
        _execution_lock: &TaskExecutionLock,
        prerequisites: Option<&EffectivePrerequisites>,
    ) -> Result<TaskOutcome> {
        self.start_prepared_with_options_locked_inner_hook(
            base,
            task_id,
            control,
            run_options,
            _execution_lock,
            prerequisites,
            None::<fn() -> std::future::Ready<()>>,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_prepared_with_options_locked_inner_hook<F, Fut>(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
        run_options: TaskOptions,
        _execution_lock: &TaskExecutionLock,
        prerequisites: Option<&EffectivePrerequisites>,
        after_queued: Option<F>,
    ) -> Result<TaskOutcome>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let (store, mut metadata, graph, repo) =
            self.load_existing_workflow(base, task_id, &control)?;
        let mut run_options = run_options;
        restore_saved_run_settings(&mut run_options, &metadata);
        if metadata.status == TaskStatus::Blocked {
            return run_outcome_from_base(base, &metadata);
        }
        if !matches!(
            metadata.status,
            TaskStatus::Backlog | TaskStatus::Queued | TaskStatus::WaitingForDependencies
        ) {
            bail!(
                "task '{task_id}' is not backlog, queued, or waiting for dependencies; current status is {:?}",
                metadata.status
            );
        }
        if metadata.automatic_split_recovery().is_some() {
            return self
                .resume_controlled_with_options_locked_inner(
                    base,
                    task_id,
                    control,
                    run_options,
                    _execution_lock,
                    prerequisites,
                )
                .await;
        }
        let settings = load_graph_execution_settings(&repo.root, &store.storage_base()?)?;
        if metadata.status == TaskStatus::Backlog {
            store.set_task_status(&mut metadata, TaskStatus::Queued)?;
            set_initial_dependency_status(base, &store, &mut metadata)?;
            if metadata.status == TaskStatus::Blocked {
                return run_outcome_from_base(base, &metadata);
            }
        }
        if let Some(after_queued) = after_queued {
            after_queued().await;
            metadata = store.read_metadata()?;
            restore_saved_run_settings(&mut run_options, &metadata);
        }
        let mut metadata =
            wait_for_run_dependencies(base, &store, metadata, TaskStatus::Queued, &control).await?;
        if matches!(
            metadata.status,
            TaskStatus::Blocked | TaskStatus::Stopped | TaskStatus::WaitingForDependencies
        ) {
            return run_outcome_from_base(base, &metadata);
        }
        settings.validate_images(
            &metadata,
            &graph,
            &run_options.with_diagram(&metadata.workflow_id, Some(&settings.diagram)),
        )?;
        let durable_prerequisites;
        let prerequisites = match prerequisites {
            Some(prerequisites) => prerequisites,
            None => {
                durable_prerequisites = EffectivePrerequisites::durable(&metadata);
                &durable_prerequisites
            }
        };
        crate::checkout_gate::admit_with_prerequisites(&store, &metadata, &control, prerequisites)?;
        persist_runtime_options_snapshot(&store, &mut metadata, &run_options)?;
        if reconcile_pinned_skill_sources(
            None,
            &graph,
            &run_options.with_diagram(&metadata.workflow_id, Some(&settings.diagram)),
            &settings.harness_config,
            &settings.model_catalog,
            &mut metadata,
            None,
        )? {
            store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
        }
        let metadata = self
            .execute_graph(
                graph,
                store,
                metadata,
                repo,
                control,
                GraphExecutionOptions {
                    storage_base: settings.storage_base,
                    fix_only: false,
                    retry_step: None,
                    recover_original_patch_step: None,
                    run_options,
                    harness_config: settings.harness_config,
                    catalog_root: settings.catalog_root,
                    model_catalog: settings.model_catalog,
                    worktrees: settings.worktrees,
                    project_environment: ProjectCommandEnvironment::default(),
                    codex_process_owner: None,
                    label_definitions: settings.label_definitions,
                },
            )
            .await?;
        let metadata = finalize_completed_task_delivery(base, metadata)?;
        run_outcome_from_base(base, &metadata)
    }

    pub async fn start_prepared(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
    ) -> Result<TaskOutcome> {
        let store = ArtifactStore::find_from(base, task_id)?;
        let execution_lock = store.acquire_execution_lock()?;
        let metadata = store.read_metadata()?;
        let run_options = restore_task_options(&metadata);
        Box::pin(self.start_prepared_with_options_locked_inner(
            base,
            task_id,
            control,
            run_options,
            &execution_lock,
            None,
        ))
        .await
    }

    pub(crate) async fn start_prepared_with_after_queued<F, Fut>(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
        after_queued: F,
    ) -> Result<TaskOutcome>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let store = ArtifactStore::find_from(base, task_id)?;
        let execution_lock = store.acquire_execution_lock()?;
        let metadata = store.read_metadata()?;
        let run_options = restore_task_options(&metadata);
        Box::pin(self.start_prepared_with_options_locked_inner_hook(
            base,
            task_id,
            control,
            run_options,
            &execution_lock,
            None,
            Some(after_queued),
        ))
        .await
    }

    pub async fn resume(&self, base: &Utf8Path, task_id: Uuid) -> Result<TaskOutcome> {
        self.resume_controlled(base, task_id, TaskControl::default())
            .await
    }

    pub async fn resume_controlled(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
    ) -> Result<TaskOutcome> {
        let store = ArtifactStore::find_from(base, task_id)?;
        let execution_lock = store.acquire_execution_lock()?;
        let mut metadata = store.read_metadata()?;
        if matches!(metadata.kind, TaskKind::SubtaskGroup { .. })
            && metadata.status == TaskStatus::Stopped
            && crate::checkout_gate::has_patch(&store)?
            && (crate::checkout_gate::cancelled(base, &metadata)?
                || crate::checkout_gate::owns(base, &metadata)?)
        {
            crate::checkout_gate::admit(&store, &metadata, &control)?;
            store.set_task_status(&mut metadata, TaskStatus::CompletedPendingDelivery)?;
            let metadata = finalize_pending_task_delivery(base, &store, metadata)?;
            return run_outcome_from_base(base, &metadata);
        }
        let run_options = restore_task_options(&metadata);
        self.resume_controlled_with_options_locked(
            base,
            task_id,
            control,
            run_options,
            &execution_lock,
        )
        .await
    }

    pub(crate) async fn resume_controlled_with_options_locked(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
        run_options: TaskOptions,
        execution_lock: &TaskExecutionLock,
    ) -> Result<TaskOutcome> {
        self.resume_controlled_with_options_locked_inner(
            base,
            task_id,
            control,
            run_options,
            execution_lock,
            None,
        )
        .await
    }

    pub(crate) async fn resume_controlled_with_options_locked_with_prerequisites(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
        run_options: TaskOptions,
        execution_lock: &TaskExecutionLock,
        prerequisites: &EffectivePrerequisites,
    ) -> Result<TaskOutcome> {
        self.resume_controlled_with_options_locked_inner(
            base,
            task_id,
            control,
            run_options,
            execution_lock,
            Some(prerequisites),
        )
        .await
    }

    async fn resume_controlled_with_options_locked_inner(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: TaskControl,
        run_options: TaskOptions,
        _execution_lock: &TaskExecutionLock,
        prerequisites: Option<&EffectivePrerequisites>,
    ) -> Result<TaskOutcome> {
        let (store, mut metadata, graph, repo) =
            self.load_existing_workflow(base, task_id, &control)?;
        let mut run_options = run_options;
        restore_saved_run_settings(&mut run_options, &metadata);
        metadata =
            wait_for_run_dependencies(base, &store, metadata, TaskStatus::Queued, &control).await?;
        if metadata.status == TaskStatus::WaitingForDependencies
            || dependency_wait_returned_terminal(&metadata)
            || (!metadata.depends_on.is_empty()
                && !evaluate_task_dependencies(base, &metadata).is_satisfied())
        {
            return run_outcome_from_base(base, &metadata);
        }
        let settings = load_graph_execution_settings(&repo.root, &store.storage_base()?)?;
        let durable_prerequisites;
        let prerequisites = match prerequisites {
            Some(prerequisites) => prerequisites,
            None => {
                durable_prerequisites = EffectivePrerequisites::durable(&metadata);
                &durable_prerequisites
            }
        };
        crate::checkout_gate::admit_with_prerequisites(&store, &metadata, &control, prerequisites)?;
        persist_runtime_options_snapshot(&store, &mut metadata, &run_options)?;
        prepare_blocked_resume_rework(&store, &mut metadata, &graph)?;
        let recover_original_patch_step = git_conflict_recovery_step(&store, &metadata, &graph);
        if recover_original_patch_step.is_none() && blocked_step_without_user_action(&metadata) {
            if metadata.status == TaskStatus::Queued {
                store.set_task_status(&mut metadata, TaskStatus::Blocked)?;
            }
            return run_outcome_from_base(base, &metadata);
        }
        if reconcile_pinned_skill_sources(
            None,
            &graph,
            &run_options.with_diagram(&metadata.workflow_id, Some(&settings.diagram)),
            &settings.harness_config,
            &settings.model_catalog,
            &mut metadata,
            None,
        )? {
            store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
        }
        let metadata = self
            .execute_graph(
                graph,
                store,
                metadata,
                repo,
                control,
                GraphExecutionOptions {
                    storage_base: settings.storage_base,
                    fix_only: false,
                    retry_step: None,
                    recover_original_patch_step,
                    run_options,
                    harness_config: settings.harness_config,
                    catalog_root: settings.catalog_root,
                    model_catalog: settings.model_catalog,
                    worktrees: settings.worktrees,
                    project_environment: ProjectCommandEnvironment::default(),
                    codex_process_owner: None,
                    label_definitions: settings.label_definitions,
                },
            )
            .await?;
        let metadata = finalize_completed_task_delivery(base, metadata)?;
        run_outcome_from_base(base, &metadata)
    }

    pub async fn retry_step(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        step_id: &str,
    ) -> Result<TaskOutcome> {
        self.retry_step_controlled(base, task_id, step_id, TaskControl::default())
            .await
    }

    pub async fn retry_step_controlled(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        step_id: &str,
        control: TaskControl,
    ) -> Result<TaskOutcome> {
        let execution_store = ArtifactStore::find_from(base, task_id)?;
        let _execution_lock = execution_store.acquire_execution_lock()?;
        let saved = execution_store.read_metadata()?;
        let saved_action = saved.action_id(step_id)?;
        let replacing_split = saved.automatic_split_recovery().is_some();
        anyhow::ensure!(
            !replacing_split || saved_action == "plan",
            "Resume automatic splitting in the owning TUI or explicitly retry Plan first"
        );
        if saved.in_plan_group() {
            anyhow::ensure!(
                control.tui_owned
                    && !(saved.plan_group().is_some()
                        && matches!(saved_action.as_str(), "plan" | "replan")),
                "Cannot retry this group step"
            );
            plan_subtasks::baseline(base, &saved)?;
        }
        if matches!(saved_action.as_str(), "plan" | "replan") && saved.has_replan() {
            anyhow::ensure!(
                saved.latest_step_execution("implement").is_none(),
                "Cannot retry planning after Implement started"
            );
        }
        require_saved_step(&saved, &saved_action)?;
        anyhow::ensure!(
            saved_action != "refactor" || saved.latest_step_execution("tests").is_none(),
            "Cannot retry Refactor after Tests started"
        );
        if saved.no_change().is_some()
            && (!saved.in_plan_group() || saved_action == "git")
            && matches!(saved_action.as_str(), "tests" | "review" | "git")
        {
            bail!("Retry Implement before retrying downstream steps after a no-change result");
        }
        if crate::task_options::disabled_builtin_review(&saved, &saved_action) {
            bail!("Cannot retry Review because it was disabled for this task.");
        }
        let (store, mut metadata, graph, repo) = if replacing_split {
            let graph = Self::validated_resume_graph(&execution_store, &saved)?;
            let repo = prepare_target(&saved.target)?;
            (execution_store, saved, graph, repo)
        } else {
            self.load_existing_workflow(base, task_id, &control)?
        };
        // Recovering an interrupted send-back can advance the active round.
        let action = metadata.action_id(step_id)?;
        let step_id = action.as_str();
        let mut run_options = restore_task_options(&metadata);
        if !metadata.depends_on.is_empty() {
            metadata =
                wait_for_run_dependencies(base, &store, metadata, TaskStatus::Queued, &control)
                    .await?;
            if metadata.status == TaskStatus::WaitingForDependencies
                || !evaluate_task_dependencies(base, &metadata).is_satisfied()
            {
                return run_outcome_from_base(base, &metadata);
            }
        }
        let settings = load_graph_execution_settings(&repo.root, &store.storage_base()?)?;
        anyhow::ensure!(
            !metadata
                .steps
                .iter()
                .any(|s| s.retry_state.conflict_review.is_some()
                    && (s.id != step_id || s.status != StepStatus::Blocked)),
            "use the extra changes checkpoint to approve, retry or stop the resolution"
        );
        crate::checkout_gate::admit(&store, &metadata, &control)?;
        persist_runtime_options_snapshot(&store, &mut metadata, &run_options)?;
        if is_git_tool_step(&graph, step_id) {
            remember_git_retry_patch(&store, &mut metadata, step_id)?;
        }
        let effective_retry_step = if conflict_scope::active(&metadata, step_id) {
            let step = graph
                .step(step_id)
                .context("missing conflict review step")?;
            conflict_scope::retry_blocked(&store, &mut metadata, step)?;
            step_id.to_owned()
        } else {
            match prepare_task_test_rework(
                &store,
                &mut metadata,
                &graph,
                TaskTestReworkRequest::ExplicitRetry {
                    requested_step: step_id,
                },
            )? {
                TaskTestReworkOutcome::Applied(rework) => metadata
                    .action_id(crate::artifacts::configuration_id(&rework.implement_step))?,
                TaskTestReworkOutcome::NotApplicable => {
                    if graph.step(step_id).is_some_and(|step| {
                        step.harness_role == Some(HarnessRole::WorkflowImplement)
                    }) && let Some(error) = metadata
                        .step(step_id)
                        .and_then(|step| step.error.as_deref())
                    {
                        store.append_failure_retry(step_id, "", error, false)?;
                    }
                    let reset = metadata.no_change().is_some();
                    metadata.step_mut(step_id)?.reset_for_retry();
                    if metadata.workflow_id == "plan_implement_review" {
                        if step_id == "plan" {
                            metadata.step_mut("plan")?.retry_state.automatic_split = None;
                            invalidate_plan_decisions(&mut metadata);
                            run_options = restore_task_options(&metadata);
                        }
                        if step_id == "replan" {
                            metadata
                                .steps
                                .retain(|s| s.id != "refactor" || s.status != StepStatus::Pending);
                        }
                        let implement = step_id == metadata.active_implementation();
                        if implement {
                            metadata.step_mut(step_id)?.retry_state.next_retry =
                                Some(crate::artifacts::RetryCause::Manual);
                        }
                        if reset && (implement || step_id == "refactor") {
                            reset_descendant_steps_after_checkpoint(
                                &store,
                                &mut metadata,
                                &graph,
                                step_id,
                            )?;
                        }
                    }
                    step_id.to_owned()
                }
                outcome => bail!("unexpected explicit test-rework outcome: {outcome:?}"),
            }
        };
        let graph = metadata.runtime_graph().context("missing graph")?;
        let pins_changed = reconcile_pinned_skill_sources(
            None,
            &graph,
            &run_options.with_diagram(&metadata.workflow_id, Some(&settings.diagram)),
            &settings.harness_config,
            &settings.model_catalog,
            &mut metadata,
            Some(&effective_retry_step),
        )?;
        if matches!(step_id, "plan" | "replan") && metadata.has_replan() {
            store.publish_checkpoint_approval(&mut metadata, step_id)?;
        } else if pins_changed {
            store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
        }

        let metadata = self
            .execute_graph(
                graph,
                store,
                metadata,
                repo,
                control,
                GraphExecutionOptions {
                    storage_base: settings.storage_base,
                    fix_only: false,
                    retry_step: Some(effective_retry_step),
                    recover_original_patch_step: None,
                    run_options,
                    harness_config: settings.harness_config,
                    catalog_root: settings.catalog_root,
                    model_catalog: settings.model_catalog,
                    worktrees: settings.worktrees,
                    project_environment: ProjectCommandEnvironment::default(),
                    codex_process_owner: None,
                    label_definitions: settings.label_definitions,
                },
            )
            .await?;
        let metadata = finalize_completed_task_delivery(base, metadata)?;
        run_outcome_from_base(base, &metadata)
    }

    fn load_existing_workflow(
        &self,
        base: &Utf8Path,
        task_id: Uuid,
        control: &TaskControl,
    ) -> Result<(ArtifactStore, TaskMetadata, WorkflowGraph, GitRepo)> {
        let store = ArtifactStore::find_from(base, task_id)?;
        let mut metadata = store.read_metadata()?;
        if metadata.automatic_split_recovery().is_some() {
            anyhow::ensure!(
                control.tui_owned,
                "Resume automatic splitting in the owning TUI"
            );
            plan_subtasks::validate_recovery(&store, &metadata)?;
        }
        if metadata.in_plan_group() {
            anyhow::ensure!(
                control.tui_owned,
                "Plan group execution requires the owning TUI"
            );
            plan_subtasks::baseline(base, &metadata)?;
        }
        let mut graph = Self::validated_resume_graph(&store, &metadata)?;
        if reconcile_queued_user_question(&store, &mut metadata)?.is_none() {
            recover_automatic_rework(control, &store, &mut metadata, &graph)?;
            graph.bind_implementation(metadata.active_implementation());
        }
        let repo = prepare_target(&metadata.target)?;
        Ok((store, metadata, graph, repo))
    }

    // Fix checks the same frozen records without consuming a queued answer or rework.
    fn validated_resume_graph(
        store: &ArtifactStore,
        metadata: &TaskMetadata,
    ) -> Result<WorkflowGraph> {
        let snapshot = metadata
            .prompt_snapshot
            .as_deref()
            .context("task metadata does not contain a Prompt Contract V2 snapshot")?;
        metadata
            .runtime_options
            .as_ref()
            .context("task metadata does not contain runtime_options")?;
        let graph = metadata
            .runtime_graph()
            .ok_or_else(|| anyhow!("task metadata does not contain a workflow graph snapshot"))?;
        for step in graph.steps() {
            if !step.prompt_catalog_id.is_empty()
                && !snapshot.templates.contains_key(&step.prompt_catalog_id)
            {
                bail!("task snapshot is missing prompt {}", step.prompt_catalog_id);
            }
            validate_delivery_rework(store, metadata, &graph, step)?;
        }
        Ok(graph)
    }

    fn execute_graph(
        &self,
        graph: WorkflowGraph,
        store: ArtifactStore,
        mut metadata: TaskMetadata,
        repo: GitRepo,
        control: TaskControl,
        mut options: GraphExecutionOptions,
    ) -> Pin<Box<dyn Future<Output = Result<TaskMetadata>> + Send + '_>> {
        Box::pin(async move {
            let mut graph = graph;
            if metadata.workflow_id == "plan_implement_review" {
                materialize_refactor(&store, &mut metadata, &options)?;
                graph = metadata.runtime_graph().context("missing graph")?;
            }
            graph.bind_implementation(metadata.active_implementation());
            let mut order = graph.topological_order();
            if metadata.no_change().is_some_and(|m| m.awaiting_approval)
                && options.retry_step.is_none()
            {
                let step = graph
                    .step(metadata.no_change_owner())
                    .context("missing implementation")?;
                let saved = metadata
                    .step(&step.id)
                    .context("missing implementation status")?;
                if saved.status == StepStatus::WaitingForUser && saved.pending_question.is_some() {
                    store.set_task_status(&mut metadata, TaskStatus::WaitingForUser)?;
                    return Ok(metadata);
                }
                // Only the gap between artifact publication and the first question
                // is undecided. A dismissed or pending checkpoint stays manual.
                if step.id != "refactor"
                    && !plan_subtasks::removes_baseline(&metadata, &step.id)
                    && saved.status == StepStatus::Completed
                    && saved.pending_question.is_none()
                    && control
                        .decision(&metadata.workflow_id, step, &options.run_options)
                        .automation
                        == StepAutomationMode::Automatic
                {
                    let path = single_retained_worktree(&metadata)
                        .context("Missing worktree. Retry Implement or Stop.")?;
                    retained_worktree_owner(&metadata, &repo, &path)?;
                    verify_no_change(&metadata, &path)?;
                    finish_no_change(&mut metadata, &step.id)?;
                    store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
                } else {
                    queue_checkpoint(
                        &store,
                        &mut metadata,
                        step,
                        NO_CHANGE_QUESTION,
                        checkpoint_presentation(step),
                    )?;
                    return Ok(metadata);
                }
            }
            if metadata.worktree_recovery.is_some() || metadata.worktree_recovery_error.is_some() {
                let next = order
                    .iter()
                    .find(|id| should_run_step(&metadata, id, options.retry_step.as_deref()));
                if next.is_none()
                    && metadata.parent_subtask.is_none()
                    && metadata.plan_group().is_none()
                {
                    if let Err(error) = blocked_worktree::finish_without_execution(
                        &store,
                        &mut metadata,
                        &repo,
                        &graph,
                    ) {
                        metadata = store.read_metadata()?;
                        metadata.worktree_recovery_error = Some(format!("{error:#}"));
                        store.set_task_status(&mut metadata, TaskStatus::Blocked)?;
                    }
                    return Ok(metadata);
                }
                if next
                    .and_then(|id| metadata.step(id))
                    .is_some_and(|step| step.status == StepStatus::WaitingForUser)
                {
                    store.set_task_status(&mut metadata, TaskStatus::WaitingForUser)?;
                    return Ok(metadata);
                }
            }
            let run_worktree =
                match blocked_worktree::acquire(&store, &mut metadata, &repo, &options.worktrees) {
                    Ok(path) => path,
                    Err(error)
                        if metadata.worktree_recovery.is_some()
                            || metadata.worktree_recovery_error.is_some() =>
                    {
                        metadata.worktree_recovery_error = Some(format!("{error:#}"));
                        store.set_task_status(&mut metadata, TaskStatus::Blocked)?;
                        return Ok(metadata);
                    }
                    Err(error) => return Err(error),
                };
            if let Some(id) = order
                .iter()
                .find(|id| should_run_step(&metadata, id, options.retry_step.as_deref()))
            {
                if graph.mutates_target() {
                    archive_previous_delivery(&store, &mut metadata)?;
                }
                metadata.step_mut(id)?.worktree = Some(run_worktree.clone());
            }
            store.set_task_status(&mut metadata, TaskStatus::Running)?;
            send_run_running(&control, metadata.id);
            let process_cwd =
                mirrored_task_process_cwd(&repo.root, &run_worktree, &metadata.target)?;
            let project_environment = resolve_project_environment(
                &process_cwd,
                &options.harness_config.project_environment,
            );
            if let Some(warning) = &project_environment.warning {
                store.append_history_event("project_environment_warning", warning, None)?;
            }
            options.project_environment = project_environment.environment;
            options.codex_process_owner =
                Some(CodexProcessPool::global().acquire_owner_with_environment(
                    &process_cwd,
                    options.project_environment.clone(),
                )?);

            let mut step_index = 0;
            let mut automatic_review_reworks = 0_u32;
            let mut restore_after_strict_read_only =
                latest_execution_was_strict_read_only(&metadata, &graph);
            while step_index < order.len() {
                if control.cancellation_token.is_cancelled() {
                    if let Some(step_id) = order.get(step_index) {
                        metadata.update_step(step_id, |step| {
                            if step.worktree.is_none() {
                                step.worktree = Some(run_worktree.clone());
                            }
                        })?;
                    }
                    stop_run(&store, &mut metadata)?;
                    return Ok(metadata);
                }

                let step_id = order[step_index].clone();
                if !should_run_step(&metadata, &step_id, options.retry_step.as_deref()) {
                    step_index += 1;
                    continue;
                }

                let step = graph
                    .step(&step_id)
                    .ok_or_else(|| anyhow!("missing step '{step_id}'"))?;

                if step.harness_role == Some(HarnessRole::Refactor)
                    && metadata
                        .step(metadata.active_implementation())
                        .is_some_and(|s| s.status == StepStatus::Skipped)
                {
                    metadata.update_step(&step_id, StepTaskMetadata::mark_skipped)?;
                    store.write_runtime_metadata_preserving_user_fields(&mut metadata)?;
                    step_index += 1;
                    continue;
                }
                if is_git_tool_step(&graph, &step_id) && metadata.parent_subtask.is_none() {
                    crate::checkout_gate::register(&store.storage_base()?, &metadata)?;
                }
                if restore_after_strict_read_only
                    && !strict_read_only_step(step)
                    && metadata
                        .step_mut(&step.id)?
                        .retry_state
                        .delivery_rework_execution
                        .is_none()
                    && let Err(error) = restore_durable_task_patch(
                        &store,
                        &metadata,
                        &graph,
                        &run_worktree,
                        &process_cwd,
                        &options,
                    )
                {
                    let message = format!(
                        "strict read-only durable patch restoration failed before step '{}': {error:#}",
                        step.id
                    );
                    metadata.update_step(&step.id, |step_meta| {
                        if step_meta.worktree.is_none() {
                            step_meta.worktree = Some(run_worktree.clone());
                        }
                        step_meta.mark_blocked(message.clone());
                    })?;
                    blocked_worktree::block(
                        &store,
                        &mut metadata,
                        options.codex_process_owner.as_deref(),
                    )?;
                    return Ok(metadata);
                }

                if metadata
                    .step(&step_id)
                    .is_some_and(|step| step.status == StepStatus::WaitingForUser)
                {
                    metadata.update_step(&step_id, |step| {
                        if step.worktree.is_none() {
                            step.worktree = Some(run_worktree.clone());
                        }
                    })?;
                    store.set_task_status(&mut metadata, TaskStatus::WaitingForUser)?;
                    return Ok(metadata);
                }

                let disposition = match self
                    .execute_step(
                        step,
                        &graph,
                        &store,
                        &mut metadata,
                        &repo,
                        &run_worktree,
                        &process_cwd,
                        &control,
                        &mut options,
                        &mut automatic_review_reworks,
                    )
                    .await
                {
                    Ok(StepDisposition::Blocked(message)) => {
                        let decision =
                            control.decision(&metadata.workflow_id, step, &options.run_options);
                        handle_blocked_step_disposition(
                            step,
                            &store,
                            &mut metadata,
                            decision.automation,
                            message,
                        )?
                    }
                    Ok(disposition) => disposition,
                    Err(error)
                        if error.is::<crate::structured_output::PendingHarnessQuestion>() =>
                    {
                        let pending =
                            error.downcast::<crate::structured_output::PendingHarnessQuestion>()?;
                        queue_harness_user_question(
                            &store,
                            &mut metadata,
                            step,
                            pending.question,
                            &pending.invocation,
                            false,
                        )?
                    }
                    Err(error) if metadata.automatic_split_recovery().is_some() => {
                        difficulty::split_block(error)
                    }
                    Err(error) => {
                        if is_patch_capture_budget_error(&error) {
                            let message = format!("{error:#}");
                            record_step_block_diagnostic(&store, &metadata, &step.id, &message)?;
                            StepDisposition::BlockedImmediate(message)
                        } else {
                            if is_provider_rate_limit_stop(&error) {
                                return Ok(metadata);
                            }
                            let message = format!("{error:#}");
                            if control.cancellation_token.is_cancelled()
                                || (step.id != "replan"
                                    && error.is::<crate::harness_adapters::AmbiguousAcpPlan>())
                                || error.is::<crate::harness_adapters::LiveAcpPermissionRequired>()
                                || error.is::<crate::harness_adapters::approval::ApprovalStop>()
                                || is_user_abort_error(&message)
                            {
                                fail_step(&store, &mut metadata, &step.id, message)?;
                                return Ok(metadata);
                            }
                            let decision =
                                control.decision(&metadata.workflow_id, step, &options.run_options);
                            handle_failed_executable_step(
                                step,
                                &store,
                                &mut metadata,
                                decision.automation,
                                message,
                            )?
                        }
                    }
                };

                send_step_finished(&control, &metadata, step);
                let restore_after_this_step = strict_read_only_step(step);
                match disposition {
                    StepDisposition::PlanGroupPublished => return Ok(metadata),
                    StepDisposition::Continue => {
                        restore_after_strict_read_only = restore_after_this_step;
                        if matches!(step.id.as_str(), "plan" | "replan")
                            && (materialize_refactor(&store, &mut metadata, &options)?
                                || metadata.step("replan").is_some())
                        {
                            graph = metadata.runtime_graph().context("missing graph")?;
                            order = graph.topological_order();
                        }
                        step_index += 1;
                    }
                    StepDisposition::WaitingForUser => {
                        store.set_task_status(&mut metadata, TaskStatus::WaitingForUser)?;
                        return Ok(metadata);
                    }
                    StepDisposition::ReworkFrom(restart_step) => {
                        restore_after_strict_read_only = restore_after_this_step;
                        step_index = order
                            .iter()
                            .position(|step_id| step_id == &restart_step)
                            .ok_or_else(|| anyhow!("missing restart step '{restart_step}'"))?;
                        graph.bind_implementation(metadata.active_implementation());
                        order = graph.topological_order();
                    }
                    StepDisposition::Blocked(message)
                    | StepDisposition::BlockedImmediate(message) => {
                        metadata.update_step(&step.id, |step_meta| {
                            step_meta.worktree = Some(run_worktree.clone());
                            step_meta.mark_blocked(message);
                        })?;
                        blocked_worktree::block(
                            &store,
                            &mut metadata,
                            options.codex_process_owner.as_deref(),
                        )?;
                        return Ok(metadata);
                    }
                    StepDisposition::Stopped => {
                        return Ok(metadata);
                    }
                }
            }

            if let Err(error) = persist_subtask_cumulative_patch(&store, &metadata, &run_worktree) {
                if !is_patch_capture_budget_error(&error) {
                    return Err(error);
                }
                let step_id = metadata
                    .step_executions
                    .iter()
                    .rev()
                    .find(|execution| graph.step(&execution.step_id).is_some())
                    .map(|execution| execution.step_id.clone())
                    .or_else(|| order.last().cloned())
                    .ok_or_else(|| anyhow!("workflow has no step for patch capture block"))?;
                let message = format!("{error:#}");
                metadata.update_step(&step_id, |step_meta| {
                    if step_meta.worktree.is_none() {
                        step_meta.worktree = Some(run_worktree.clone());
                    }
                    step_meta.mark_blocked(message.clone());
                })?;
                record_step_block_diagnostic(&store, &metadata, &step_id, &message)?;
                blocked_worktree::block(
                    &store,
                    &mut metadata,
                    options.codex_process_owner.as_deref(),
                )?;
                return Ok(metadata);
            }
            if metadata.in_plan_group()
                && let Err(e) = plan_subtasks::capture(&store, &mut metadata, &run_worktree)
            {
                metadata.dependency_blocker = Some(format!("Group verification failed: {e:#}"));
                blocked_worktree::block(
                    &store,
                    &mut metadata,
                    options.codex_process_owner.as_deref(),
                )?;
                return Ok(metadata);
            }
            drop(options.codex_process_owner.take());
            release_completed_run_worktree(&store, &mut metadata, &repo, &run_worktree)?;
            publish_completion(&graph, &store, &mut metadata)?;
            Ok(metadata)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_step<'a>(
        &'a self,
        step: &'a Step,
        graph: &'a WorkflowGraph,
        store: &'a ArtifactStore,
        metadata: &'a mut TaskMetadata,
        repo: &'a GitRepo,
        run_worktree: &'a Utf8Path,
        process_cwd: &'a Utf8Path,
        control: &'a TaskControl,
        options: &'a mut GraphExecutionOptions,
        automatic_review_reworks: &'a mut u32,
    ) -> Pin<Box<dyn Future<Output = Result<StepDisposition>> + Send + 'a>> {
        Box::pin(async move {
            if crate::task_options::builtin_review_step_disabled(
                &metadata.workflow_id,
                &step.id,
                options.run_options.review_minimum,
            ) || crate::task_options::disabled_builtin_review(metadata, &step.id)
            {
                metadata.update_step(&step.id, StepTaskMetadata::mark_skipped)?;
                store.write_runtime_metadata_preserving_user_fields(metadata)?;
                return Ok(StepDisposition::Continue);
            }
            match &step.kind {
                StepKind::Harness => {
                    self.execute_harness_step(
                        step,
                        graph,
                        store,
                        metadata,
                        repo,
                        run_worktree,
                        process_cwd,
                        control,
                        options,
                        automatic_review_reworks,
                    )
                    .await
                }
                StepKind::Tool { tool } => {
                    self.execute_tool_step(
                        step,
                        graph,
                        tool,
                        store,
                        metadata,
                        repo,
                        run_worktree,
                        process_cwd,
                        control,
                        options,
                        automatic_review_reworks,
                    )
                    .await
                }
                StepKind::AskUser { question } => {
                    self.execute_ask_user_step(
                        step,
                        graph,
                        question,
                        store,
                        metadata,
                        repo,
                        run_worktree,
                        process_cwd,
                        control,
                        options,
                    )
                    .await
                }
            }
        })
    }

    async fn stop_if_provider_rate_limited(
        &self,
        request: ProviderRateLimitRequest,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        step_id: &str,
        worktree: Option<&Utf8Path>,
    ) -> Result<()> {
        let harness = request.harness;
        let check = self.rate_limit_reader.check(request).await;
        let Some(details) = check.reached_details() else {
            return Ok(());
        };
        let stop = stop_step_for_provider_rate_limit(
            store, metadata, step_id, harness, worktree, details,
        )?;
        Err(anyhow!(stop))
    }

    fn convert_provider_rate_limit_error(
        &self,
        harness: HarnessKind,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        step_id: &str,
        worktree: Option<&Utf8Path>,
        result: Result<HarnessResponse>,
    ) -> Result<HarnessResponse> {
        match result {
            Err(error) => {
                if let Some(details) = provider_rate_limit_error_details(harness, &error) {
                    let stop = stop_step_for_provider_rate_limit(
                        store, metadata, step_id, harness, worktree, &details,
                    )?;
                    return Err(anyhow!(stop));
                }
                Err(error)
            }
            ok => ok,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_harness_step(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        repo: &GitRepo,
        run_worktree: &Utf8Path,
        process_cwd: &Utf8Path,
        control: &TaskControl,
        options: &mut GraphExecutionOptions,
        automatic_review_reworks: &mut u32,
    ) -> Result<StepDisposition> {
        // A crash can leave the validated Markdown on disk before the checkpoint
        // transaction. Resume the decision without submitting another request.
        if step.harness_role == Some(HarnessRole::Replan)
            && metadata
                .step(&step.id)
                .is_some_and(|s| s.status == StepStatus::Running)
        {
            let path = store
                .latest_execution(&step.id)?
                .output_path(step.artifact_format);
            if path.try_exists()? {
                let artifact = path.strip_prefix(store.root())?.as_str().replace('\\', "/");
                let markdown = store.read_markdown_artifact(&step.id)?;
                let decision = control.decision(&metadata.workflow_id, step, &options.run_options);
                return self
                    .finish_replan(
                        store,
                        metadata,
                        step,
                        artifact,
                        markdown,
                        decision.automation,
                        control,
                        &options.storage_base,
                    )
                    .await;
            }
        }
        let plan_step = difficulty::plan_step(metadata, step);
        if plan_step
            && options.retry_step.as_deref() != Some("plan")
            && difficulty::recoverable(store, metadata, step)?
        {
            options
                .refresh(store, metadata)
                .context(crate::harness_adapters::approval::ApprovalStop)?;
            let harness = metadata.step("plan").and_then(|plan| plan.harness);
            // Exclude time spent stopped and reopen the same execution for classification.
            let plan = metadata.step_mut("plan")?;
            let start = match (plan.started_at, plan.completed_at) {
                (Some(start), Some(end)) => OffsetDateTime::now_utc() - (end - start),
                (Some(start), None) => start,
                (None, _) => OffsetDateTime::now_utc(),
            };
            plan.started_at = Some(start);
            let execution = metadata
                .step_executions
                .iter_mut()
                .rev()
                .find(|e| e.step_id == "plan")
                .context("missing Plan execution")?;
            execution.started_at = start;
            execution.completed_at = None;
            execution.outcome = None;
            mark_step_resumed_running(store, metadata, step, run_worktree, harness)?;
            send_step_started(control, store, metadata, step, run_worktree);
            return self
                .finish_plan(
                    step,
                    graph,
                    store,
                    metadata,
                    run_worktree,
                    control,
                    options,
                    automatic_review_reworks,
                )
                .await;
        }
        let cwd = process_cwd.to_path_buf();
        let (base_prompt, rework_at) = render_lifecycle_prompt(step, graph, store)?;
        let (base_prompt, mut answer_index) =
            prompt_with_user_answers(base_prompt, store, step, 0)?;
        let step_meta = metadata
            .step(&step.id)
            .context("missing harness step metadata")?;
        let resume_running_step = step_meta.status == StepStatus::Running;
        let mut delivery_rework = step_meta.retry_state.delivery_rework_execution;
        let preserve_refresh_edits = task_has_mutating_progress(store, metadata, graph)?;
        let apply_parent_patch_after_refresh =
            subtask_parent_patch_applies_after_refresh(metadata, preserve_refresh_edits);
        if step.harness_role == Some(HarnessRole::Refactor) {
            refactor::prepare(store, metadata, run_worktree)?;
        }
        let implementation = step.harness_role == Some(HarnessRole::WorkflowImplement);
        let restored = ImplementationRetryInput::resume(store, metadata, step)?;
        let mut retry_input = match restored {
            Some(mut input) => {
                if let Some(repair) = input.repair_prompt.take() {
                    let (prompt, last_index) =
                        prompt_with_user_answers(repair, store, step, input.repair_answer_index)?;
                    input.repair_prompt = Some(prompt);
                    input.repair_answer_index = last_index;
                }
                input
            }
            None if implementation => ImplementationRetryInput::default(),
            None => ImplementationRetryInput {
                repair_prompt: persisted_prompt_for_resumed_structured_retry(
                    store,
                    metadata,
                    step,
                    &base_prompt,
                )?,
                ..ImplementationRetryInput::default()
            },
        };
        let skill = resolved_step_skill(step, &options.run_options);
        let image_attachments = if step.id == "replan" {
            Vec::new()
        } else {
            workflow_image_attachments_for_request(store, metadata)?
        };
        // Replaying an up-to-date retained worktree through git apply changes its index.
        // Preserve the exact state against which a paused provider action was reviewed.
        let continuing_provider = resume_running_step
            && delivery_rework.is_none()
            && (crate::muse::Recovery::continuing(store, &step.id, &cwd)?
                || crate::harness_adapters::AcpRecovery::continues_in_workspace(store, &step.id, &cwd)?)
            // An interrupted reset can already be at target HEAD while apply is still pending.
            && !store.latest_execution(&step.id)?.root().join(RETRY_PREFLIGHT_PATCH).try_exists()?
            && GitRepo::head_sha_at(run_worktree)? == repo.head_sha()?;
        let plan_preflight_runs = workflow_plan_preflight_applies(step) && !continuing_provider;
        let implement_preflight_runs =
            workflow_implement_preflight_applies(step) || delivery_rework.is_some();
        let mut preflight_before_attempt = implement_preflight_runs && !continuing_provider;
        let mut lifecycle_refresh_before_step = workflow_lifecycle_refresh_applies(step)
            && delivery_rework.is_none()
            && !continuing_provider;
        let mut step_started = false;
        loop {
            if step_started {
                // A retry can fail before preflight reaches the provider.
                forward_harness_event(
                    control,
                    HarnessStreamEvent::Progress {
                        step_id: step.id.clone(),
                        update: crate::agent_progress::Update::Reset,
                    },
                );
            }
            options
                .refresh(store, metadata)
                .context(crate::harness_adapters::approval::ApprovalStop)?;
            let (profile, selection, continuing) =
                options.attempt_profile(step, store, metadata, process_cwd)?;
            let role = selection.role;
            let (harness, mut harness_options) = (profile.harness, profile.harness_options());
            if step.harness_role == Some(HarnessRole::Replan)
                || crate::diagnostic::origin(metadata).is_some()
            {
                harness_options.force_codex_read_only_without_full_access();
            }
            if crate::diagnostic::origin(metadata).is_some() {
                harness_options.opencode_agent = None;
            }
            if !image_attachments.is_empty() {
                let validation = options
                    .model_catalog
                    .validate_image_input(harness, harness_options.model.as_deref());
                if step.harness_role == Some(HarnessRole::Refactor) {
                    // The accepted implementation is already recoverable. Offer the
                    // normal Refactor retry or restore decision before any request.
                    validation?;
                } else {
                    validation.context(crate::harness_adapters::approval::ApprovalStop)?;
                }
            }

            let acp_plan = harness.uses_provider_defaults()
                && matches!(
                    step.harness_role,
                    Some(HarnessRole::WorkflowPlan | HarnessRole::Replan)
                )
                && step.artifact_format == StepArtifactFormat::Markdown;

            self.stop_if_provider_rate_limited(
                ProviderRateLimitRequest {
                    harness,
                    harness_role: role,
                    step_id: step.id.clone(),
                    cwd: cwd.clone(),
                    codex_process_owner: options.codex_process_owner.clone(),
                    project_environment: options.project_environment.clone(),
                    model: harness_options.model.clone(),
                },
                store,
                metadata,
                &step.id,
                Some(run_worktree),
            )
            .await?;
            if !step_started {
                if resume_running_step {
                    mark_step_resumed_running(store, metadata, step, run_worktree, Some(harness))?;
                } else {
                    mark_step_running(store, metadata, step, run_worktree, Some(harness))?;
                }
                send_step_started(control, store, metadata, step, run_worktree);
                step_started = true;
            }
            // A pending answer belongs to the effort recorded on its invocation.
            let mut effort_recovery = None;
            if !continuing
                && step.mode == StepMode::Mutating
                && let Some(at) = rework_at
                && let Some(record) = store
                    .latest_review_rework(&step.id)?
                    .filter(|r| r.requested_at == at && r.effort.is_some())
            {
                let ctx = review_effort::ReviewEffortContext::with_options(
                    metadata,
                    &record.review_step,
                    step,
                    &options.harness_config,
                    &options.model_catalog,
                    &options.run_options,
                );
                let mut record = record;
                record.implement_step.clone_from(&step.id);
                let decision = match ctx.validate(store, metadata, &record)? {
                    review_effort::Resolution::Ready(d) => d,
                    review_effort::Resolution::Ask(q) => {
                        return persist_user_question(store, metadata, step, *q);
                    }
                };
                if decision.manual
                    && let Some(value) = &decision.requested
                {
                    effort_recovery = Some(ctx.question(metadata, &record, value));
                }
                harness_options.effort.clone_from(&decision.requested);
                let exec = metadata
                    .step_executions
                    .iter_mut()
                    .rev()
                    .find(|e| e.step_id == step.id)
                    .context("missing repair execution")?;
                exec.review_effort = Some(Box::new(decision));
                store.write_runtime_metadata_preserving_user_fields(metadata)?;
            }
            store.write_logs(&step.id, "", "")?;
            let mut logs = StepLogBuffer::default();
            let attempt = metadata
                .step(&step.id)
                .map(|step| step.attempts)
                .unwrap_or(1);
            let repair_base = retry_input.repair_prompt.as_ref().unwrap_or(&base_prompt);
            let mut request_prompt = repair_base.clone();
            append_implementation_retry_context(
                &mut request_prompt,
                step,
                store,
                attempt,
                &retry_input,
                rework_at,
            )?;
            let mut preflight_note = None;
            ensure_step_attempt_transcript_artifact(store, metadata, &step.id, attempt)?;
            if lifecycle_refresh_before_step {
                lifecycle_refresh_before_step = false;
                match self
                    .run_workflow_lifecycle_worktree_refresh(
                        step,
                        graph,
                        store,
                        metadata,
                        repo,
                        run_worktree,
                        process_cwd,
                        control,
                        options,
                        preserve_refresh_edits,
                        apply_parent_patch_after_refresh,
                        &mut logs,
                    )
                    .await
                {
                    Ok(LifecycleWorktreeRefreshOutcome::Ready) => {}
                    Ok(LifecycleWorktreeRefreshOutcome::Waiting) => {
                        logs.flush_attempt_transcript(store, &step.id, attempt)?;
                        logs.flush_logs(store, &step.id)?;
                        return Ok(StepDisposition::WaitingForUser);
                    }
                    Ok(LifecycleWorktreeRefreshOutcome::Blocked(message)) => {
                        logs.flush_attempt_transcript(store, &step.id, attempt)?;
                        store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                        record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                        return Ok(StepDisposition::BlockedImmediate(message));
                    }
                    Err(error) => {
                        logs.flush_attempt_transcript(store, &step.id, attempt)?;
                        logs.flush_logs(store, &step.id)?;
                        let message = format!("{error:#}");
                        record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                        if is_patch_capture_budget_error(&error) {
                            return Ok(StepDisposition::BlockedImmediate(message));
                        }
                        return Err(error);
                    }
                }
            }
            if plan_preflight_runs && metadata.plan_member().is_none() {
                run_workflow_plan_preflight(
                    store,
                    metadata,
                    repo,
                    run_worktree,
                    &step.id,
                    attempt,
                    &mut logs,
                )?;
            }
            if preflight_before_attempt {
                preflight_before_attempt = false;
                let preflight = self
                    .run_workflow_implement_preflight(
                        step,
                        graph,
                        store,
                        metadata,
                        delivery_rework,
                        repo,
                        run_worktree,
                        process_cwd,
                        control,
                        options,
                        &mut logs,
                    )
                    .await;
                logs.flush_attempt_transcript(store, &step.id, attempt)?;
                logs.flush_logs(store, &step.id)?;
                let preflight = match preflight {
                    Ok(preflight) => preflight,
                    Err(error) => {
                        let message = format!("{error:#}");
                        record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                        if is_patch_capture_budget_error(&error) {
                            return Ok(StepDisposition::BlockedImmediate(message));
                        }
                        return Err(error);
                    }
                };
                match preflight {
                    ImplementPreflightOutcome::Ready { prompt_note } => {
                        let execution = metadata
                            .latest_step_execution(&step.id)
                            .context("missing preflight execution")?;
                        crate::artifacts::remove_file_if_exists(
                            store
                                .root()
                                .join(&execution.execution_dir)
                                .join(RETRY_PREFLIGHT_PATCH),
                        )?;
                        if delivery_rework.take().is_some() {
                            metadata
                                .step_mut(&step.id)?
                                .retry_state
                                .delivery_rework_execution = None;
                            store.write_runtime_metadata_preserving_user_fields(metadata)?;
                        }
                        if let Some(note) = prompt_note {
                            let _ = write!(
                                request_prompt,
                                "\n\nImplementation preflight note:\n{note}"
                            );
                            preflight_note = Some(note);
                        }
                    }
                    ImplementPreflightOutcome::Waiting => {
                        return Ok(StepDisposition::WaitingForUser);
                    }
                    ImplementPreflightOutcome::HardBlock(message) => {
                        record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                        return Ok(StepDisposition::BlockedImmediate(message));
                    }
                    ImplementPreflightOutcome::Blocked(message) => {
                        record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                        return Ok(StepDisposition::Blocked(message));
                    }
                }
            }
            ensure_task_process_cwd(&cwd)?;
            store.write_prompt(&step.id, &request_prompt)?;
            logs.flush_attempt_transcript(store, &step.id, attempt)?;
            logs.flush_logs(store, &step.id)?;

            let read_only_snapshot = read_only_worktree_snapshot(step, run_worktree)?;
            let (event_sender, event_receiver) = mpsc::unbounded_channel();
            let (live_answer_sender, live_answer_receiver) =
                std::sync::mpsc::channel::<HarnessLiveAnswer>();
            let live_answer_receiver = control
                .live_answer_receiver
                .as_ref()
                .map(|_| Arc::new(std::sync::Mutex::new(live_answer_receiver)));
            let mut stream_capture =
                transcript_stream_capture_for_attempt(store, &step.id, attempt)?;
            // Only the first request of an explicit retry replaces the interview,
            // even when that request uses a different provider.
            let acp_recovery = crate::harness_adapters::AcpRecovery::for_harness(
                harness,
                store,
                &step.id,
                options.retry_step.as_deref(),
            )?;
            let muse = crate::muse::Recovery::task(
                harness,
                store,
                &step.id,
                options.retry_step.as_deref() == Some(&step.id),
            );
            if options.retry_step.as_deref() == Some(&step.id) {
                options.retry_step = None;
            }
            let mut request = HarnessRequest {
                harness,
                harness_role: role,
                step_id: step.id.clone(),
                skill: skill.clone(),
                skill_source: request_skill_source(metadata, step, harness, skill.as_deref()),
                prompt: request_prompt.clone(),
                image_attachments: image_attachments.clone(),
                cwd: cwd.clone(),
                output_schema: step.output_schema.clone(),
                output_format: step.artifact_format,
                timeout: step.timeout(),
                mode: step.mode,
                permission: step.permission,
                options: harness_options.clone(),
                execution: HarnessExecution::new(
                    HarnessExecutionControl {
                        steering: None,
                        cancellation_token: control.cancellation_token.clone(),
                        attempt,
                        live_answer_receiver,
                        question_auto_answer: options.run_options.question_auto_answer,
                    },
                    HarnessExecutionOutput::new(
                        Some(event_sender),
                        Some(store.stdout_path(&step.id)),
                        Some(store.stderr_path(&step.id)),
                        Some(store.step_transcript_path(&step.id)),
                    ),
                    HarnessExecutionWorkspace::new(
                        options.codex_process_owner.clone(),
                        Some(run_worktree.to_path_buf()),
                        options.project_environment.clone(),
                    )
                    .with_muse(muse)
                    .with_acp_recovery(acp_recovery)
                    .with_catalog_root(&options.catalog_root)
                    .with_prompt_snapshot(metadata.prompt_snapshot.clone()),
                ),
            };
            request.execution.output.selection = Some(Box::new(selection.clone()));

            let images = metadata
                .step_execution(&step.id, attempt)
                .map(|e| {
                    crate::tui::image_history::ImageStore::execution(store, &step.id, e.sequence)
                })
                .transpose()?;
            request.execution.output.images = images.clone();
            if request.harness.real_kind() == HarnessKind::Muse
                && step.artifact_format == StepArtifactFormat::Json
            {
                request.execution.output.muse_validation = Some(Arc::new(MuseValidation::Step(
                    Box::new(step.clone()),
                    metadata.input.clone(),
                )));
            }
            request.execution.workspace.diagnostic = crate::diagnostic::origin(metadata).is_some();
            let native_requested = request.options.requested_approval()
                == crate::harness_adapters::ApprovalPolicy::Auto
                && crate::harness_adapters::approval::supports_native_auto(harness);
            if native_requested
                && step.harness_role == Some(HarnessRole::WorkflowImplement)
                && step.mode == StepMode::Mutating
                && !request.execution.workspace.diagnostic
            {
                retained_worktree_owner(metadata, repo, run_worktree)
                    .context(crate::harness_adapters::approval::ApprovalStop)?;
                let root = request
                    .execution
                    .workspace
                    .workspace_writable_root
                    .as_deref()
                    .filter(|root| *root == run_worktree)
                    .context("invalid implementation writable root")
                    .context(crate::harness_adapters::approval::ApprovalStop)?;
                crate::harness_adapters::approval::verify_workspace(root, &request.cwd)
                    .context(crate::harness_adapters::approval::ApprovalStop)?;
                request.execution.workspace.verified_implementation = true;
            }
            request.execution.workspace.retain_thread =
                control.tui_owned && metadata.is_user_ask() && step.id == "ask";

            if let Err(error) = self
                .stop_if_provider_rate_limited(
                    ProviderRateLimitRequest {
                        harness: request.harness,
                        harness_role: request.harness_role,
                        step_id: request.step_id.clone(),
                        cwd: request.cwd.clone(),
                        codex_process_owner: request
                            .execution
                            .workspace
                            .codex_process_owner
                            .clone(),
                        project_environment: request
                            .execution
                            .workspace
                            .project_environment
                            .clone(),
                        model: request.options.model.clone(),
                    },
                    store,
                    metadata,
                    &step.id,
                    request
                        .execution
                        .workspace
                        .workspace_writable_root
                        .as_deref(),
                )
                .await
            {
                if is_provider_rate_limit_stop(&error) {
                    return Ok(StepDisposition::Stopped);
                }
                return Err(error);
            }

            // Preflight can legitimately move HEAD. The implementation itself must
            // leave its work in the diff against that exact checkout.
            let implementation_head = (metadata.workflow_id
                == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
                && (step.id == metadata.active_implementation() || step.id == "refactor"))
                .then(|| GitRepo::head_sha_at(run_worktree))
                .transpose()?;
            if metadata.in_plan_group()
                && step.id == metadata.active_implementation()
                && let Some(head) = &implementation_head
            {
                plan_subtasks::freeze_baseline(store, metadata, &step.id, run_worktree, head)?;
            }
            let response = self
                .execute_harness_request_with_events(
                    request,
                    event_receiver,
                    live_answer_sender,
                    store,
                    metadata,
                    step,
                    control,
                    &mut stream_capture,
                )
                .await;
            // Never reset a detached commit in an automatic retry, even if the
            // request failed or returned an invalid report.
            if let Some(head) = &implementation_head
                && let Err(error) =
                    GitRepo::ensure_head_at(run_worktree, head, "Implementation worktree")
            {
                return Ok(StepDisposition::BlockedImmediate(format!(
                    "{error:#}. Recover the committed changes as worktree edits before retrying Implement."
                )));
            }
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    if is_provider_rate_limit_stop(&error) {
                        return Ok(StepDisposition::Stopped);
                    }
                    if let Some(disposition) = handle_harness_read_only_guard(
                        &read_only_snapshot,
                        step,
                        store,
                        metadata,
                        control,
                        attempt,
                        &format!("read-only step '{}'", step.id),
                        &stream_capture,
                    )? {
                        return Ok(disposition);
                    }
                    let recovery = effort_recovery
                        .as_ref()
                        .filter(|_| review_effort::rejected(&error));
                    if recovery.is_some()
                        || error.is::<crate::acp::Stalled>()
                        || (step.id != "replan" && error.is::<crate::harness_adapters::AmbiguousAcpPlan>())
                        || error.is::<crate::harness_adapters::LiveAcpPermissionRequired>()
                        || error.is::<crate::harness_adapters::approval::ApprovalStop>()
                        // A failed native invocation may already have submitted work.
                        || native_requested
                        || (acp_plan && control.cancellation_token.is_cancelled())
                        || !retry_available(metadata, step, RetryCounter::Process)?
                    {
                        logs.flush_logs(store, &step.id)?;
                        append_harness_log_transcript_segments_if_not_streamed(
                            store,
                            &step.id,
                            attempt,
                            &stream_capture,
                        )?;
                        append_attempt_transcript_stream_text(
                            store,
                            &step.id,
                            attempt,
                            &stream_capture,
                            TranscriptStreamKind::Stderr,
                            &format!("{error:#}"),
                        )?;
                        if error.is::<crate::acp::Stalled>() {
                            let message = format!("{error:#}");
                            metadata
                                .update_step(&step.id, |meta| meta.mark_blocked(message.clone()))?;
                            store.append_stderr_log(&step.id, &format!("{message}\n"))?;
                            stop_run(store, metadata)?;
                            return Ok(StepDisposition::Stopped);
                        }
                        if let Some(question) = recovery {
                            return persist_user_question(store, metadata, step, question.clone());
                        }
                        if native_requested
                            && !error.is::<crate::harness_adapters::approval::ApprovalStop>()
                        {
                            return Err(
                                error.context(crate::harness_adapters::approval::ApprovalStop)
                            );
                        }
                        return Err(error);
                    }
                    let error_note = format!("{error:#}");
                    logs.flush_logs(store, &step.id)?;
                    append_harness_log_transcript_segments_if_not_streamed(
                        store,
                        &step.id,
                        attempt,
                        &stream_capture,
                    )?;
                    append_attempt_transcript_stream_text(
                        store,
                        &step.id,
                        attempt,
                        &stream_capture,
                        TranscriptStreamKind::Stderr,
                        &error_note,
                    )?;
                    if harness.real_kind() == HarnessKind::Codex {
                        // Malformed JSON and a failed continuation can also take
                        // the process retry path before local schema validation.
                        let (prompt, last) = prompt_with_user_answers(
                            repair_base.clone(),
                            store,
                            step,
                            answer_index,
                        )?;
                        if last > answer_index {
                            answer_index = last;
                            retry_input.repair_answer_index = last;
                            retry_input.repair_prompt = Some(prompt);
                        }
                    }
                    retry_input.process_error = bounded_non_empty_prompt_note(Some(&error_note));
                    record_retry_attempt(
                        store,
                        metadata,
                        &step.id,
                        RetryCounter::Process,
                        implementation.then_some(&retry_input),
                    )?;
                    preflight_before_attempt = implement_preflight_runs;
                    continue;
                }
            };
            if let Some(disposition) = handle_harness_read_only_guard(
                &read_only_snapshot,
                step,
                store,
                metadata,
                control,
                attempt,
                &format!("read-only step '{}'", step.id),
                &stream_capture,
            )? {
                return Ok(disposition);
            }
            record_harness_final_prompt(store, &step.id, &response)?;

            logs.flush_logs(store, &step.id)?;
            append_response_logs_if_missing(store, &step.id, &response)?;
            append_unstreamed_response_transcript_segments(
                store,
                &step.id,
                attempt,
                &stream_capture,
                &response,
            )?;
            if let Some(user_question) = response.user_question {
                return queue_harness_user_question(
                    store,
                    metadata,
                    step,
                    user_question,
                    &step.id,
                    false,
                );
            }
            let validation_input = metadata.input.clone();
            let validation_context = WorkflowOutputSemanticContext {
                task_worktree: Some(run_worktree),
                input: validation_input.as_ref(),
            };
            let review_blocked = response
                .actual_invocation
                .as_ref()
                .and_then(|a| a.approval.as_ref())
                .is_some_and(|a| a.review_blocked);
            let validated = validate_response(step, &response, &validation_context);
            match validated.and_then(|mut output| {
                if let Some(images) = &images
                    && !images.take_prepared()
                {
                    let mut events = Vec::new();
                    match &mut output {
                        HarnessOutput::Markdown(body) => {
                            let capture = images.handoff(body);
                            *body = capture.text;
                            events = capture.events;
                            anyhow::ensure!(
                                !body.trim().is_empty(),
                                "Empty Markdown after image capture"
                            );
                        }
                        HarnessOutput::Json(value) => {
                            images.prose(value, &mut events);
                            validate_json(value, &step.output_schema)?;
                            validate_workflow_output_semantics(step, value, &validation_context)?;
                        }
                    }
                    if !events.is_empty() {
                        let boundary =
                            store.append_attempt_transcript_events(&step.id, attempt, &events)?;
                        send_transcript_boundary(control, &step.id, boundary);
                    }
                }
                let no_change = if step.mode == StepMode::Mutating {
                    let mut value = output.as_json()?.clone();
                    let marker = enrich_mutating_output(
                        run_worktree,
                        store,
                        step,
                        &mut value,
                        metadata,
                        implementation_head.filter(|_| !review_blocked),
                    )?;
                    validate_workflow_output_semantics(step, &value, &validation_context)?;
                    output = HarnessOutput::Json(value);
                    marker
                } else {
                    None
                };
                Ok((output, no_change))
            }) {
                Ok((HarnessOutput::Markdown(plan), _)) if plan_step => {
                    let artifact = store.write_markdown_artifact(&step.id, &plan)?;
                    metadata.step_mut(&step.id)?.artifact = Some(artifact);
                    options
                        .refresh(store, metadata)
                        .context(crate::harness_adapters::approval::ApprovalStop)?;
                    // `finish_plan` reconciles and persists the classification
                    // and labeling `Pending` states together in one write.
                    return self
                        .finish_plan(
                            step,
                            graph,
                            store,
                            metadata,
                            run_worktree,
                            control,
                            options,
                            automatic_review_reworks,
                        )
                        .await;
                }
                Ok((HarnessOutput::Markdown(markdown), _))
                    if step.harness_role == Some(HarnessRole::Replan) =>
                {
                    let artifact = store.stage_markdown_artifact(&step.id, &markdown)?;
                    let decision =
                        control.decision(&metadata.workflow_id, step, &options.run_options);
                    return self
                        .finish_replan(
                            store,
                            metadata,
                            step,
                            artifact,
                            markdown,
                            decision.automation,
                            control,
                            &options.storage_base,
                        )
                        .await;
                }
                Ok((output, no_change)) => {
                    let mut decision =
                        control.decision(&metadata.workflow_id, step, &options.run_options);
                    if (step.id == "refactor"
                        || plan_subtasks::removes_baseline(metadata, &step.id))
                        && no_change.is_some()
                    {
                        decision.automation = StepAutomationMode::Manual;
                    }
                    if step.id == "refactor" && decision.automation == StepAutomationMode::Manual {
                        // Publish completion and the pending decision together, as for Plan.
                        write_completed_artifact(store, metadata, step, &output)?;
                        metadata.step_mut(&step.id)?.retry_state.no_change = no_change;
                    } else if let Some(marker) = no_change {
                        // Failed artifact writes can retry this step. Publish the
                        // marker and any skips together only after the write succeeds.
                        write_completed_artifact(store, metadata, step, &output)?;
                        metadata.step_mut(&step.id)?.retry_state.no_change = Some(marker);
                        if decision.automation == StepAutomationMode::Automatic {
                            finish_no_change(metadata, &step.id)?;
                        }
                        store.write_runtime_metadata_preserving_user_fields(metadata)?;
                    } else {
                        complete_step(store, metadata, step, &output)?;
                    }
                    return handle_completed_step(
                        step,
                        graph,
                        store,
                        metadata,
                        &output,
                        decision,
                        automatic_review_reworks,
                    );
                }
                Err(error) if is_patch_capture_budget_error(&error) => {
                    return Err(error);
                }
                Err(error) if is_running_task_delivery_item_error(&error) => return Err(error),
                Err(error) if review_blocked => {
                    return Err(error.context(crate::harness_adapters::approval::ApprovalStop));
                }
                Err(error) if retry_available(metadata, step, RetryCounter::StructuredRepair)? => {
                    let mut prompt = if implementation {
                        repair_base.clone()
                    } else {
                        request_prompt
                    };
                    if implementation && let Some(note) = preflight_note {
                        let _ = write!(prompt, "\n\nImplementation preflight note:\n{note}");
                    }
                    if harness.real_kind() == HarnessKind::Codex {
                        // Include answers recorded during this invocation that
                        // were absent from its opening prompt.
                        (prompt, answer_index) =
                            prompt_with_user_answers(prompt, store, step, answer_index)?;
                    }
                    let repair_prompt = retry_prompt_for_invalid_output(
                        store,
                        &prompt,
                        step.artifact_format,
                        &error,
                        rejected_output_for_retry(&response),
                    )?;
                    retry_input.repair_answer_index = answer_index;
                    retry_input.repair_prompt = Some(repair_prompt);
                    record_retry_attempt(
                        store,
                        metadata,
                        &step.id,
                        RetryCounter::StructuredRepair,
                        implementation.then_some(&retry_input),
                    )?;
                    if let Some(prompt) = &retry_input.repair_prompt {
                        store.write_prompt(&step.id, prompt)?;
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_workflow_lifecycle_worktree_refresh(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        repo: &GitRepo,
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        control: &TaskControl,
        options: &GraphExecutionOptions,
        preserve_edits: bool,
        apply_parent_patch_after_refresh: bool,
        logs: &mut StepLogBuffer,
    ) -> Result<LifecycleWorktreeRefreshOutcome> {
        let review_input =
            match conflict_scope::continuation(store, metadata, step, cwd, repo, Phase::Refresh) {
                Ok(Continuation::Approved) => {
                    refresh_final_patch_from_worktree(store, metadata, cwd)?;
                    conflict_scope::finish(store, metadata, step)?;
                    return Ok(LifecycleWorktreeRefreshOutcome::Ready);
                }
                Ok(Continuation::Normal) => None,
                Ok(Continuation::Replay(input)) => Some(input),
                Err(error) => {
                    return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                        "{error:#}"
                    )));
                }
            };
        let mut replay = PatchReplay::load(store, metadata, step, cwd)?;
        let target_head = repo.head_sha()?;
        let worktree_head = GitRepo::head_sha_at(cwd)?;
        let worktree_repo = GitRepo {
            root: cwd.to_path_buf(),
        };
        let worktree_dirty = !worktree_repo.dirty_status_entries()?.is_empty();
        if review_input.is_none()
            && replay.pending.is_none()
            && !worktree_dirty
            && worktree_head == target_head
            && !apply_parent_patch_after_refresh
        {
            return apply_subtask_parent_patch_after_refresh(
                store,
                metadata,
                cwd,
                logs,
                apply_parent_patch_after_refresh,
            );
        }

        // Route the first inherited replay through the same durable conflict
        // and stale-HEAD handling as any other lifecycle patch.
        let inherited = if apply_parent_patch_after_refresh && metadata.plan_member().is_some() {
            let patch = plan_subtasks::baseline(&store.storage_base()?, metadata)?;
            let path = store.inherited_patch_path();
            if path.exists() {
                anyhow::ensure!(fs::read(&path)? == patch, "Inherited patch changed");
            } else {
                crate::artifacts::write_atomic_bytes(&path, &patch)?;
            }
            let p = metadata
                .parent_subtask
                .as_mut()
                .and_then(|p| p.workflow.as_mut())
                .context("Missing assignment")?;
            p.inherited_digest = Some(crate::hashing::sha256_hex(&patch));
            store.write_runtime_metadata_preserving_user_fields(metadata)?;
            Some(patch)
        } else {
            None
        };
        let apply_parent_patch_after_refresh =
            apply_parent_patch_after_refresh && inherited.is_none();
        let restore_durable_patch = strict_read_only_step(step);
        let patch = if let Some(saved) = &mut replay.pending {
            saved
                .read_original_patch(&replay.phase_file)?
                .context("missing paused lifecycle patch")?
        } else if let Some(input) = review_input {
            input
        } else if let Some(inherited) = inherited {
            inherited
        } else if restore_durable_patch {
            read_durable_task_patch(store)?
        } else if preserve_edits {
            GitRepo::diff_binary(cwd)?
        } else {
            Vec::new()
        };
        let touched_paths = GitRepo::patch_touched_paths_from_bytes(&patch);

        loop {
            let target_head = replay.prepare_worktree(
                repo,
                cwd,
                process_cwd,
                options,
                logs,
                "workflow lifecycle refresh",
            )?;

            if crate::git::is_blank_patch(&patch) {
                if restore_durable_patch {
                    logs.push_stdout(
                        "workflow lifecycle refresh: no durable task patch to replay before strict read-only step",
                    );
                } else if preserve_edits {
                    logs.push_stdout(
                        "workflow lifecycle refresh: no retained task edits to replay",
                    );
                } else {
                    logs.push_stdout(
                        "workflow lifecycle refresh: no prior mutating progress; reset retained worktree state",
                    );
                }
                if let Some(actual) = target_head_changed(repo, &target_head)? {
                    let message = format!(
                        "target HEAD changed from {target_head} to {actual} during lifecycle worktree refresh"
                    );
                    if retry_available(metadata, step, RetryCounter::LifecycleRefreshStaleHead)? {
                        logs.push_stdout(&format!("{message}; replaying against new HEAD"));
                        consume_retry(
                            store,
                            metadata,
                            step,
                            RetryCounter::LifecycleRefreshStaleHead,
                        )?;
                        continue;
                    }
                    return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                        "{message}; retry limit exceeded"
                    )));
                }
                let outcome = apply_subtask_parent_patch_after_refresh(
                    store,
                    metadata,
                    cwd,
                    logs,
                    apply_parent_patch_after_refresh,
                )?;
                if matches!(outcome, LifecycleWorktreeRefreshOutcome::Ready)
                    && let Some(actual) = target_head_changed(repo, &target_head)?
                {
                    let message = format!(
                        "target HEAD changed from {target_head} to {actual} during lifecycle worktree refresh"
                    );
                    if retry_available(metadata, step, RetryCounter::LifecycleRefreshStaleHead)? {
                        logs.push_stdout(&format!("{message}; replaying against new HEAD"));
                        consume_retry(
                            store,
                            metadata,
                            step,
                            RetryCounter::LifecycleRefreshStaleHead,
                        )?;
                        continue;
                    }
                    return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                        "{message}; retry limit exceeded"
                    )));
                }
                return Ok(outcome);
            }

            logs.push_stdout("workflow lifecycle refresh: replaying retained task edits");
            let (apply, conflicts) = replay.apply(
                cwd,
                &target_head,
                ReplayPatch::Bytes(&patch),
                &touched_paths,
            )?;
            logs.push_git_output(&apply);
            let apply_log_text = git_command_output_text(&apply);
            if apply.success {
                record_step_auxiliary_text(
                    store,
                    metadata,
                    &step.id,
                    WORKTREE_REFRESH_GIT_APPLY_LOG,
                    &apply_log_text,
                    StepAuxiliaryArtifactKind::Log,
                )?;
                if let Err(error) =
                    validate_workflow_conflict_resolution(cwd, &target_head, &touched_paths)
                {
                    return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                        "{error:#}"
                    )));
                }
                if let Some(actual) = target_head_changed(repo, &target_head)? {
                    let message = format!(
                        "target HEAD changed from {target_head} to {actual} during lifecycle worktree refresh"
                    );
                    if retry_available(metadata, step, RetryCounter::LifecycleRefreshStaleHead)? {
                        logs.push_stdout(&format!("{message}; replaying against new HEAD"));
                        consume_retry(
                            store,
                            metadata,
                            step,
                            RetryCounter::LifecycleRefreshStaleHead,
                        )?;
                        continue;
                    }
                    return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                        "{message}; retry limit exceeded"
                    )));
                }
                conflict_scope::finish(store, metadata, step)?;
                refresh_final_patch_from_worktree(store, metadata, cwd)?;
                return Ok(LifecycleWorktreeRefreshOutcome::Ready);
            }

            if conflicts.is_empty() {
                record_step_auxiliary_text(
                    store,
                    metadata,
                    &step.id,
                    WORKTREE_REFRESH_GIT_APPLY_LOG,
                    &apply_log_text,
                    StepAuxiliaryArtifactKind::Log,
                )?;
                return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                    "workflow lifecycle refresh patch replay failed: {}",
                    apply.stderr.trim()
                )));
            }

            let attempt = metadata
                .step(&step.id)
                .map(|step| step.attempts)
                .unwrap_or_default();
            logs.flush_attempt_transcript(store, &step.id, attempt)?;

            let outcome = self
                .run_worktree_refresh_conflict_resolution(
                    step,
                    graph,
                    store,
                    metadata,
                    cwd,
                    process_cwd,
                    &target_head,
                    &conflicts,
                    &touched_paths,
                    &patch,
                    &apply.stderr,
                    Some(ConflictResolutionTextArtifact {
                        file_name: WORKTREE_REFRESH_GIT_APPLY_LOG,
                        text: apply_log_text,
                        kind: StepAuxiliaryArtifactKind::Log,
                    }),
                    control,
                    options,
                )
                .await?;
            logs.push_response(&outcome.response);
            if !outcome.resolution.resolved {
                return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                    "workflow lifecycle refresh conflict-resolution harness reported unresolved conflicts: {}",
                    outcome.resolution.summary
                )));
            }

            if let Err(error) = validate_resolved_index(cwd, &target_head) {
                return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                    "{error:#}"
                )));
            }
            if let Some(actual) = target_head_changed(repo, &target_head)? {
                let message = format!(
                    "target HEAD changed from {target_head} to {actual} during lifecycle worktree refresh conflict resolution"
                );
                if retry_available(metadata, step, RetryCounter::LifecycleRefreshStaleHead)? {
                    replay.clear_pending()?;
                    logs.push_stdout(&format!("{message}; replaying against new HEAD"));
                    consume_retry(
                        store,
                        metadata,
                        step,
                        RetryCounter::LifecycleRefreshStaleHead,
                    )?;
                    continue;
                }
                return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                    "{message}; retry limit exceeded"
                )));
            }

            match conflict_scope::propose(
                store,
                metadata,
                step,
                cwd,
                Phase::Refresh,
                &target_head,
                &patch,
                &conflicts,
                &outcome.resolution.summary,
                outcome.execution_sequence,
            ) {
                Ok(true) => return Ok(LifecycleWorktreeRefreshOutcome::Waiting),
                Ok(false) => replay.clear_pending()?,
                Err(error) => {
                    return Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
                        "{error:#}"
                    )));
                }
            }
            conflict_scope::finish(store, metadata, step)?;
            refresh_final_patch_from_worktree(store, metadata, cwd)?;
            return Ok(LifecycleWorktreeRefreshOutcome::Ready);
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_workflow_implement_preflight(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        delivery_rework: Option<u32>,
        repo: &GitRepo,
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        control: &TaskControl,
        options: &GraphExecutionOptions,
        logs: &mut StepLogBuffer,
    ) -> Result<ImplementPreflightOutcome> {
        let review_input = match conflict_scope::continuation(
            store,
            metadata,
            step,
            cwd,
            repo,
            Phase::Preflight,
        ) {
            Ok(Continuation::Approved) => {
                conflict_scope::finish(store, metadata, step)?;
                return Ok(ImplementPreflightOutcome::Ready {
                    prompt_note: Some("The user approved the resolved preflight edits.".into()),
                });
            }
            Ok(Continuation::Normal) => None,
            Ok(Continuation::Replay(input)) => Some(input),
            Err(error) => return Ok(ImplementPreflightOutcome::HardBlock(format!("{error:#}"))),
        };
        let mut replay = PatchReplay::load(store, metadata, step, cwd)?;
        let retry_patch = replay.phase_file.with_file_name(RETRY_PREFLIGHT_PATCH);
        let saved_retry_patch = read_optional_preflight_patch(&retry_patch)?;
        if implement_preflight_fast_path_ready(
            step,
            store,
            metadata,
            &replay,
            review_input.as_deref(),
            delivery_rework,
            saved_retry_patch.as_deref(),
            repo,
            cwd,
        )? {
            logs.push_stdout(
                "workflow implement preflight: retained worktree already at target HEAD; skipping replay",
            );
            return Ok(ImplementPreflightOutcome::Ready { prompt_note: None });
        }
        let patch = if let Some(saved) = &mut replay.pending {
            saved
                .read_original_patch(&replay.phase_file)?
                .context("missing paused preflight patch")?
        } else if let Some(input) = review_input {
            input
        } else if let Some(sequence) = delivery_rework {
            let path = store.execution(sequence)?.delivery_rework_patch_path();
            logs.push_stdout(&format!(
                "workflow implement preflight: restoring submitted delivery patch {path}"
            ));
            fs::read(&path).with_context(|| format!("reading submitted delivery patch {path}"))?
        } else if let Some(patch) = saved_retry_patch {
            patch
        } else {
            anyhow::ensure!(
                GitRepo::conflicted_paths_at(cwd)?.is_empty(),
                "Cannot capture implementation edits from an unresolved index without the original preflight patch"
            );
            let patch = GitRepo::diff_binary(cwd)?;
            let patch = if patch.is_empty()
                && step.id == metadata.active_implementation()
                && plan_subtasks::before_first_mutation(metadata)
            {
                plan_subtasks::initial_patch(store, metadata)?
            } else {
                patch
            };
            // A stop between reset and apply must also preserve edits made after handoff.
            if !crate::git::is_blank_patch(&patch) {
                crate::artifacts::write_atomic_bytes(&retry_patch, &patch)?;
            }
            patch
        };
        let touched_paths = GitRepo::patch_touched_paths_from_bytes(&patch);

        loop {
            let target_head = replay.prepare_worktree(
                repo,
                cwd,
                process_cwd,
                options,
                logs,
                "workflow implement preflight",
            )?;

            if crate::git::is_blank_patch(&patch) {
                logs.push_stdout("workflow implement preflight: no implementation edits to replay");
                return Ok(ImplementPreflightOutcome::Ready { prompt_note: None });
            }

            logs.push_stdout(
                "workflow implement preflight: replaying existing implementation edits",
            );
            let (apply, conflicts) = replay.apply(
                cwd,
                &target_head,
                ReplayPatch::Bytes(&patch),
                &touched_paths,
            )?;
            logs.push_git_output(&apply);
            let apply_log_text = git_command_output_text(&apply);
            if apply.success {
                record_step_auxiliary_text(
                    store,
                    metadata,
                    &step.id,
                    "git_apply.log",
                    &apply_log_text,
                    StepAuxiliaryArtifactKind::Log,
                )?;
                if let Err(error) =
                    validate_workflow_conflict_resolution(cwd, &target_head, &touched_paths)
                {
                    return Ok(ImplementPreflightOutcome::Blocked(format!("{error:#}")));
                }
                if let Some(actual) = target_head_changed(repo, &target_head)? {
                    let message =
                        format!("target HEAD changed from {target_head} to {actual} during replay");
                    if retry_available(metadata, step, RetryCounter::ImplementPreflightStaleHead)? {
                        logs.push_stdout(&format!("{message}; replaying against new HEAD"));
                        consume_retry(
                            store,
                            metadata,
                            step,
                            RetryCounter::ImplementPreflightStaleHead,
                        )?;
                        continue;
                    }
                    return Ok(ImplementPreflightOutcome::Blocked(format!(
                        "{message}; retry limit exceeded"
                    )));
                }
                conflict_scope::finish(store, metadata, step)?;
                return Ok(ImplementPreflightOutcome::Ready {
                    prompt_note: Some(format!(
                        "Existing implementation edits were replayed onto target HEAD {target_head} before this attempt."
                    )),
                });
            }

            if conflicts.is_empty() {
                record_step_auxiliary_text(
                    store,
                    metadata,
                    &step.id,
                    "git_apply.log",
                    &apply_log_text,
                    StepAuxiliaryArtifactKind::Log,
                )?;
                return Ok(ImplementPreflightOutcome::Blocked(format!(
                    "implementation preflight patch replay failed: {}",
                    apply.stderr.trim()
                )));
            }

            let attempt = metadata
                .step(&step.id)
                .map(|step| step.attempts)
                .unwrap_or_default();
            logs.flush_attempt_transcript(store, &step.id, attempt)?;

            let outcome = self
                .run_implement_preflight_conflict_resolution(
                    step,
                    graph,
                    store,
                    metadata,
                    cwd,
                    process_cwd,
                    &target_head,
                    &conflicts,
                    &touched_paths,
                    &patch,
                    &apply.stderr,
                    Some(ConflictResolutionTextArtifact {
                        file_name: "git_apply.log",
                        text: apply_log_text,
                        kind: StepAuxiliaryArtifactKind::Log,
                    }),
                    control,
                    options,
                )
                .await?;
            logs.push_response(&outcome.response);
            if !outcome.resolution.resolved {
                return Ok(ImplementPreflightOutcome::Blocked(format!(
                    "implementation preflight conflict-resolution harness reported unresolved conflicts: {}",
                    outcome.resolution.summary
                )));
            }

            if let Err(error) = validate_resolved_index(cwd, &target_head) {
                return Ok(ImplementPreflightOutcome::Blocked(format!("{error:#}")));
            }
            if let Some(actual) = target_head_changed(repo, &target_head)? {
                let message = format!(
                    "target HEAD changed from {target_head} to {actual} during conflict resolution"
                );
                if retry_available(metadata, step, RetryCounter::ImplementPreflightStaleHead)? {
                    replay.clear_pending()?;
                    logs.push_stdout(&format!("{message}; replaying against new HEAD"));
                    consume_retry(
                        store,
                        metadata,
                        step,
                        RetryCounter::ImplementPreflightStaleHead,
                    )?;
                    continue;
                }
                return Ok(ImplementPreflightOutcome::Blocked(format!(
                    "{message}; retry limit exceeded"
                )));
            }

            match conflict_scope::propose(
                store,
                metadata,
                step,
                cwd,
                Phase::Preflight,
                &target_head,
                &patch,
                &conflicts,
                &outcome.resolution.summary,
                outcome.execution_sequence,
            ) {
                Ok(true) => return Ok(ImplementPreflightOutcome::Waiting),
                Ok(false) => replay.clear_pending()?,
                Err(error) => {
                    return Ok(ImplementPreflightOutcome::HardBlock(format!("{error:#}")));
                }
            }
            conflict_scope::finish(store, metadata, step)?;
            return Ok(ImplementPreflightOutcome::Ready {
                prompt_note: Some(format!(
                    "Existing implementation edits were replayed onto target HEAD {target_head}; replay conflicts were resolved before this attempt."
                )),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_harness_request_with_events(
        &self,
        mut request: HarnessRequest,
        mut event_receiver: mpsc::UnboundedReceiver<HarnessStreamEvent>,
        live_answer_sender: std::sync::mpsc::Sender<HarnessLiveAnswer>,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        step: &Step,
        control: &TaskControl,
        stream_capture: &mut TranscriptStreamCapture,
    ) -> Result<HarnessResponse> {
        let attempt = request.execution.control.attempt;
        let request_harness = request.harness;
        let worktree = request.execution.workspace.workspace_writable_root.clone();
        let invocation_index = begin_harness_invocation_audit(store, metadata, &step.id, &request)?;
        request.execution.control.steering =
            control.steering_for(store, metadata, &step.id, attempt, invocation_index);
        let _live_usage =
            register_live_acp_usage(control, metadata, &step.id, invocation_index, &mut request);
        let idle_recovery_notes = request.execution.idle_recovery_notes_handle();
        let approval = request.execution.output.track_approval();
        let mut stream_formatter = CodexJsonlDisplayFormatter::for_harness(request.harness);
        let usage_persisted = track_acp_usage_persistence(&mut request);
        let response = async {
            self.adapters.execute(request).await.map_err(|error| {
                if approval.borrow().as_ref().is_some_and(|a| a.review_blocked) {
                    error.context(crate::harness_adapters::approval::ApprovalStop)
                } else {
                    error
                }
            })
        };
        tokio::pin!(response);
        let mut live_answer_sender = Some(live_answer_sender);
        let mut pending_live_question: Option<PendingLiveHarnessQuestion> = None;
        let mut cancelled_during_live_question = false;
        let mut events_open = true;
        let mut event_batcher = HarnessStreamBatcher::default();

        loop {
            if !events_open {
                let result = normalize_live_question_cancellation(
                    response.await,
                    cancelled_during_live_question,
                );
                flush_harness_event_formatter(
                    store,
                    control,
                    &step.id,
                    attempt,
                    stream_capture,
                    &mut stream_formatter,
                    &mut event_batcher,
                )?;
                flush_harness_event_batcher(
                    store,
                    control,
                    &step.id,
                    attempt,
                    stream_capture,
                    &mut event_batcher,
                )?;
                event_batcher.flush_pending_usage(store, metadata)?;
                if let Some(pending) = pending_live_question.take() {
                    pending.close(store, control, &step.id, attempt)?;
                }
                finish_harness_invocation_audit_for_result(
                    store,
                    metadata,
                    &step.id,
                    invocation_index,
                    &result,
                    &approval,
                    idle_recovery_notes.snapshot(),
                )?;
                return self.convert_provider_rate_limit_error(
                    request_harness,
                    store,
                    metadata,
                    &step.id,
                    worktree.as_deref(),
                    result,
                );
            }

            tokio::select! {
                result = &mut response => {
                    let result = normalize_live_question_cancellation(result, cancelled_during_live_question);
                    while let Ok(event) = event_receiver.try_recv() {
                        record_harness_invocation_event(
                            store,
                            metadata,
                            &step.id,
                            &step.id,
                            invocation_index,
                            &step.id,
                            attempt,
                            control,
                            usage_persisted.as_ref(),
                            event,
                            stream_capture,
                            &mut stream_formatter,
                            &mut event_batcher,
                            None,
                        )?;
                    }
                    flush_harness_event_formatter(
                        store,
                        control,
                        &step.id,
                        attempt,
                        stream_capture,
                        &mut stream_formatter,
                        &mut event_batcher,
                    )?;
                    flush_harness_event_batcher(
                        store,
                        control,
                        &step.id,
                        attempt,
                        stream_capture,
                        &mut event_batcher,
                    )?;
                    event_batcher.flush_pending_usage(store, metadata)?;
                    if let Some(pending) = pending_live_question.take() {
                        pending.close(store, control, &step.id, attempt)?;
                    }
                    finish_harness_invocation_audit_for_result(
                        store,
                        metadata,
                        &step.id,
                        invocation_index,
                        &result,
                        &approval,
                        idle_recovery_notes.snapshot(),
                    )?;
                    return self.convert_provider_rate_limit_error(
                        request_harness,
                        store,
                        metadata,
                        &step.id,
                        worktree.as_deref(),
                        result,
                    );
                }
                _ = control.cancellation_token.cancelled(), if pending_live_question.is_some() => {
                    if let Some(pending) = pending_live_question.take() {
                        flush_harness_event_batcher(
                            store, control, &step.id, attempt, stream_capture, &mut event_batcher,
                        )?;
                        event_batcher.flush_pending_usage(store, metadata)?;
                        pending.close(store, control, &step.id, attempt)?;
                        if !pending.batch.first.kind.correlated() {
                            live_answer_sender.take();
                        }
                    }
                    cancelled_during_live_question = true;
                }
                live_answer = receive_live_harness_answer(control, pending_live_question.as_ref()), if pending_live_question.is_some() => {
                    let Some(answer) = live_answer? else {
                        // Close the adapter channel so the invocation audit finishes normally.
                        pending_live_question.take();
                        live_answer_sender.take();
                        continue;
                    };
                    let matches = pending_live_question.as_ref().is_some_and(|pending| pending.matches_answer(&answer));
                    if !matches {
                        continue;
                    }
                    let pending = pending_live_question.take().expect("pending live question");
                    flush_harness_event_batcher(
                        store, control, &step.id, attempt, stream_capture, &mut event_batcher,
                    )?;
                    let sender = live_answer_sender
                        .as_ref()
                        .ok_or_else(|| anyhow!("live harness answer receiver closed"))?;
                    pending_live_question = complete_live_harness_question(
                        store,
                        metadata,
                        control,
                        pending,
                        &step.id,
                        attempt,
                        answer,
                        stream_capture,
                        sender,
                    )?;
                }
                _ = async {
                    if let Some(deadline) = event_batcher.flush_deadline() {
                        tokio::time::sleep_until(deadline).await;
                    }
                }, if event_batcher.has_pending() => {
                    flush_due_harness_event_batcher(
                        store,
                        control,
                        &step.id,
                        attempt,
                        stream_capture,
                        &mut event_batcher,
                    )?;
                    event_batcher.flush_due_usage(store, metadata)?;
                }
                event = event_receiver.recv() => {
                    let Some(event) = event else {
                        flush_harness_event_formatter(
                            store,
                            control,
                            &step.id,
                            attempt,
                            stream_capture,
                            &mut stream_formatter,
                            &mut event_batcher,
                        )?;
                        flush_harness_event_batcher(
                            store,
                            control,
                            &step.id,
                            attempt,
                            stream_capture,
                            &mut event_batcher,
                        )?;
                        events_open = false;
                        continue;
                    };
                    if let HarnessStreamEvent::UserQuestion { step_id, batch } = &event
                        && *step_id == step.id
                    {
                        event_batcher.flush_pending_usage(store, metadata)?;
                        let pending = start_live_harness_question(
                            store,
                            metadata,
                            step,
                            control,
                            None,
                            &step.id,
                            attempt,
                            batch.clone(),
                            stream_capture,
                            &mut stream_formatter,
                            &mut event_batcher,
                        )?;
                        pending_live_question = Some(pending);
                        continue;
                    }
                    record_harness_invocation_event(
                        store,
                        metadata,
                        &step.id,
                        &step.id,
                        invocation_index,
                        &step.id,
                        attempt,
                        control,
                        usage_persisted.as_ref(),
                        event,
                        stream_capture,
                        &mut stream_formatter,
                        &mut event_batcher,
                        None,
                    )?;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_tool_step<'a>(
        &'a self,
        step: &'a Step,
        graph: &'a WorkflowGraph,
        tool: &'a ToolSpec,
        store: &'a ArtifactStore,
        metadata: &'a mut TaskMetadata,
        repo: &'a GitRepo,
        run_worktree: &'a Utf8Path,
        process_cwd: &'a Utf8Path,
        control: &'a TaskControl,
        options: &'a GraphExecutionOptions,
        automatic_review_reworks: &'a mut u32,
    ) -> Pin<Box<dyn Future<Output = Result<StepDisposition>> + Send + 'a>> {
        Box::pin(async move {
            let cwd = process_cwd.to_path_buf();
            let resume_running_tool_step = metadata
                .step(&step.id)
                .is_some_and(|step| step.status == StepStatus::Running);
            let resume_git_conflict_continuation = matches!(tool, ToolSpec::Git { .. })
                && git_conflict_resolution_continuation_pending(store, metadata, &step.id)?;
            let preserve_refresh_edits = task_has_mutating_progress(store, metadata, graph)?;
            let apply_parent_patch_after_refresh =
                subtask_parent_patch_applies_after_refresh(metadata, preserve_refresh_edits);
            if resume_git_conflict_continuation || resume_running_tool_step {
                mark_step_resumed_running(store, metadata, step, run_worktree, None)?;
            } else {
                mark_step_running(store, metadata, step, run_worktree, None)?;
            }
            send_step_started(control, store, metadata, step, run_worktree);
            let attempt = metadata
                .step(&step.id)
                .map(|step| step.attempts)
                .unwrap_or(1);
            ensure_step_attempt_transcript_artifact(store, metadata, &step.id, attempt)?;
            if workflow_lifecycle_refresh_applies(step) {
                let mut logs = StepLogBuffer::default();
                let outcome = self
                    .run_workflow_lifecycle_worktree_refresh(
                        step,
                        graph,
                        store,
                        metadata,
                        repo,
                        run_worktree,
                        process_cwd,
                        control,
                        options,
                        preserve_refresh_edits,
                        apply_parent_patch_after_refresh,
                        &mut logs,
                    )
                    .await;
                logs.flush_attempt_transcript(store, &step.id, attempt)?;
                logs.flush_logs(store, &step.id)?;
                match outcome {
                    Ok(LifecycleWorktreeRefreshOutcome::Ready) => {}
                    Ok(LifecycleWorktreeRefreshOutcome::Waiting) => {
                        return Ok(StepDisposition::WaitingForUser);
                    }
                    Ok(LifecycleWorktreeRefreshOutcome::Blocked(message)) => {
                        record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                        return Ok(StepDisposition::BlockedImmediate(message));
                    }
                    Err(error) => {
                        let message = format!("{error:#}");
                        record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                        if is_patch_capture_budget_error(&error) {
                            return Ok(StepDisposition::BlockedImmediate(message));
                        }
                        return Err(error);
                    }
                }
            }

            let (value, block) = match tool {
                ToolSpec::RunTests { commands } => {
                    let commands = options
                        .run_options
                        .run_test_commands_for_step(&step.id)
                        .unwrap_or(commands);
                    let read_only_snapshot = read_only_worktree_snapshot(step, run_worktree)?;
                    let result = run_test_commands(
                        &cwd,
                        commands,
                        &control.cancellation_token,
                        &options.project_environment,
                        TestRunOptions::workflow(step_timeout_or_default(step)),
                        test_progress_recorder(store, control, &step.id, attempt)?,
                    )
                    .await;
                    let attempt = metadata
                        .step(&step.id)
                        .map(|step| step.attempts)
                        .unwrap_or(1);
                    if let Some(disposition) = handle_workflow_read_only_guard(
                        &read_only_snapshot,
                        step,
                        store,
                        metadata,
                        control,
                        attempt,
                        &format!("read-only step '{}'", step.id),
                    )? {
                        return Ok(disposition);
                    }
                    let result = result?;
                    let failed = !result.passed;
                    let value = serde_json::to_value(result)?;
                    let output = HarnessOutput::Json(value);
                    complete_step(store, metadata, step, &output)?;
                    let decision =
                        control.decision(&metadata.workflow_id, step, &options.run_options);
                    if failed {
                        let automatic = decision.automation == StepAutomationMode::Automatic;
                        return handle_failed_tests_step(step, graph, store, metadata, automatic);
                    }
                    return handle_completed_step(
                        step,
                        graph,
                        store,
                        metadata,
                        &output,
                        decision,
                        automatic_review_reworks,
                    );
                }
                ToolSpec::CollectPatch => {
                    let (patch, changed_files) = GitRepo::capture_worktree_changes(run_worktree)?;
                    let patch_rel = store.write_patch_artifacts(&step.id, &patch)?;
                    metadata.step_mut(&step.id)?.patch = patch_rel.clone();
                    let result = CollectPatchResult {
                        changed_files,
                        patch_artifact: patch_rel,
                    };
                    (serde_json::to_value(result)?, None)
                }
                ToolSpec::Gate { artifact } => {
                    let gated = store.read_artifact(artifact)?;
                    let passed = gate_artifact_passed(
                        review_minimum(metadata),
                        graph.step(artifact),
                        gated,
                    )?;
                    let summary = if passed {
                        format!("artifact '{artifact}' passed gate")
                    } else {
                        format!("artifact '{artifact}' blocked the workflow")
                    };
                    let result = GateResult {
                        passed,
                        summary: summary.clone(),
                    };
                    (serde_json::to_value(result)?, (!passed).then_some(summary))
                }
                ToolSpec::FinalizeResult {
                    patch_artifact,
                    commit_intent_artifact,
                    tests_artifact,
                    summary_artifact,
                } => {
                    let result = finalize_result_artifact(
                        store,
                        patch_artifact,
                        commit_intent_artifact,
                        tests_artifact.as_deref(),
                        summary_artifact.as_deref(),
                    )?;
                    (serde_json::to_value(result)?, None)
                }
                ToolSpec::Git {
                    tests_step,
                    commands,
                } => {
                    let commands = options
                        .run_options
                        .run_test_commands_for_step(tests_step)
                        .unwrap_or(commands);
                    return self
                        .execute_git_tool_step(
                            step,
                            graph,
                            store,
                            metadata,
                            repo,
                            control,
                            options,
                            run_worktree,
                            process_cwd,
                            tests_step,
                            commands,
                            resume_git_conflict_continuation,
                            resume_running_tool_step,
                        )
                        .await;
                }
            };

            let output = HarnessOutput::Json(value);
            complete_step(store, metadata, step, &output)?;

            let decision = control.decision(&metadata.workflow_id, step, &options.run_options);
            match block {
                Some(message) => Ok(StepDisposition::Blocked(message)),
                None => handle_completed_step(
                    step,
                    graph,
                    store,
                    metadata,
                    &output,
                    decision,
                    automatic_review_reworks,
                ),
            }
        })
    }

    /// Run the automatic PR UI preview for the `git` step against the
    /// exact captured `final.patch`. Returns `Ok(false)` only when the
    /// user cancelled (explicit Stop); every other failure is recorded
    /// as a non-blocking warning and returns `Ok(true)`.
    #[allow(clippy::too_many_arguments)]
    async fn run_git_step_pr_ui_preview(
        &self,
        step: &Step,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        cwd: &Utf8Path,
        head_sha: &str,
        patch: &[u8],
        control: &TaskControl,
        options: &GraphExecutionOptions,
        logs: &mut StepLogBuffer,
    ) -> Result<bool> {
        const GIT_UI_PREVIEW_INVOCATION: &str = "git_ui_preview";
        let base = options.storage_base.clone();
        let preview_id = Uuid::new_v4();
        let attempt = metadata
            .step(&step.id)
            .map(|step_meta| step_meta.attempts.max(1))
            .unwrap_or(1);
        let execution_sequence = metadata
            .latest_step_execution(&step.id)
            .map(|execution| execution.sequence);
        let execution_dir = metadata
            .latest_step_execution(&step.id)
            .map(|execution| execution.execution_dir.clone())
            .unwrap_or_default();
        let snapshot_dir_rel = if execution_dir.is_empty() {
            format!(
                "steps/{}/executions/{}/ui-preview",
                step.id,
                execution_sequence.unwrap_or(0)
            )
        } else {
            format!("{execution_dir}/ui-preview")
        };
        let diff_digest = crate::ui_preview_store::diff_digest_for_patch(Some(head_sha), patch);
        let mut keep_ids: BTreeSet<Uuid> = metadata
            .step_executions
            .iter()
            .filter_map(|execution| execution.ui_preview.as_ref().map(|r| r.preview_id))
            .collect();
        keep_ids.insert(preview_id);
        let progress_lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let progress_sink = progress_lines.clone();
        let progress: crate::ui_preview_runner::UiPreviewProgressCallback =
            Arc::new(move |detail: String| {
                if let Ok(mut lines) = progress_sink.lock() {
                    lines.push(detail);
                }
            });
        let config = crate::ui_preview_runner::UiPreviewRunConfig {
            base: base.clone(),
            config_base: Some(options.catalog_root.clone()),
            preview_id,
            source: crate::ui_preview_store::UiPreviewSourceSpec::TaskStep {
                task_id: metadata.id,
                step_id: step.id.clone(),
                execution_sequence,
                title_hint: step.id.clone(),
            },
            patch_input: Some(crate::ui_preview_store::TaskPatchPreviewInput {
                repo_root: cwd.to_path_buf(),
                base_rev: Some(head_sha.to_owned()),
                patch: patch.to_vec(),
                target_label: step.id.clone(),
            }),
            timeout: Duration::from_secs(crate::ui_preview_runner::PR_UI_PREVIEW_TIMEOUT_SECS),
            keep_ids,
            token: control.cancellation_token.clone(),
            force_rerun: false,
            progress_callback: Some(progress),
        };
        let result =
            crate::ui_preview_runner::run_ui_preview_headless(self.adapters.clone(), config).await;
        let progress_text = progress_lines
            .lock()
            .map(|lines| lines.join("\n"))
            .unwrap_or_default();
        let record_audit = |metadata: &mut TaskMetadata,
                            response: &HarnessResponse,
                            request: &HarnessRequest,
                            status: HarnessInvocationStatus,
                            error: Option<String>|
         -> Option<u32> {
            let mut audit_request = request.clone();
            // Distinct auxiliary invocation step_id keeps `git`'s primary
            // harness and execution invocation intact while aggregating usage.
            audit_request.step_id = GIT_UI_PREVIEW_INVOCATION.to_owned();
            audit_request.execution.control.attempt = attempt;
            let index =
                begin_harness_invocation_audit(store, metadata, &step.id, &audit_request).ok()?;
            let finish = HarnessInvocationAuditFinish {
                status,
                actual: response.actual_invocation.clone(),
                usage: Some(response.usage),
                request_usage: Some(response.request_usage.clone()),
                error,
                idle_recovery_notes: Vec::new(),
            };
            let _ = finish_harness_invocation_audit(store, metadata, &step.id, index, finish);
            Some(index)
        };
        let next_invocation = |store: &ArtifactStore, step_id: &str| -> u32 {
            store
                .read_harness_invocations(step_id)
                .ok()
                .and_then(|invocations| {
                    invocations
                        .last()
                        .map(|audit| audit.invocation_index.saturating_add(1))
                })
                .unwrap_or(1)
        };
        match result {
            crate::ui_preview_runner::UiPreviewExecutionResult::Completed {
                record,
                cache_hit,
                response,
                request,
            } => {
                let audit_invocation =
                    if !cache_hit && let (Some(response), Some(request)) = (&response, &request) {
                        record_audit(
                            metadata,
                            response,
                            request,
                            HarnessInvocationStatus::Completed,
                            None,
                        )
                    } else {
                        None
                    };
                let invocation =
                    audit_invocation.unwrap_or_else(|| next_invocation(store, &step.id));
                // Task-owned snapshot (immune to global LRU pruning).
                let dest_dir = store.root().join(&snapshot_dir_rel);
                let images_src = crate::ui_preview_store::preview_images_dir(&base, record.id);
                let mut warning: Option<String> = None;
                if let Err(error) = crate::ui_preview_store::save_task_ui_preview_snapshot(
                    &dest_dir,
                    &record,
                    &images_src,
                ) {
                    warning = Some(format!(
                        "UI preview snapshot could not be saved: {}",
                        redact_secrets(&format!("{error:#}"))
                    ));
                }
                let change_count = record.changes.len();
                let summary = record.summary.clone();
                if let Some(execution) = metadata
                    .step_executions
                    .iter_mut()
                    .rev()
                    .find(|execution| execution.step_id == step.id)
                {
                    execution.ui_preview = Some(crate::artifacts::TaskUiPreviewRef {
                        preview_id: record.id,
                        snapshot_dir: snapshot_dir_rel.clone(),
                        diff_digest: diff_digest.clone(),
                        change_count,
                        summary: summary.clone(),
                        cache_hit,
                        warning: warning.clone(),
                    });
                }
                if let Some(warning_text) = &warning {
                    if let Ok(step_meta) = metadata.step_mut(&step.id)
                        && !step_meta.warnings.iter().any(|w| w == warning_text)
                    {
                        step_meta.warnings.push(warning_text.clone());
                    }
                    logs.push_stdout(&format!("warning: {warning_text}"));
                }
                let aux_text = format!(
                    "UI preview{}\n\n{summary}\n\n{progress_text}",
                    if cache_hit {
                        " (reused from cache)"
                    } else {
                        ""
                    }
                );
                upsert_git_ui_preview_transcript(
                    store,
                    metadata,
                    &step.id,
                    invocation,
                    crate::artifacts::TranscriptStatus::Completed,
                    &aux_text,
                )?;
                store.write_runtime_metadata_preserving_user_fields(metadata)?;
                if cache_hit {
                    logs.push_stdout(&format!(
                        "UI preview reused from cache ({change_count} change(s))"
                    ));
                } else {
                    logs.push_stdout(&format!("UI preview captured ({change_count} change(s))"));
                }
                Ok(true)
            }
            crate::ui_preview_runner::UiPreviewExecutionResult::Failed {
                message,
                response,
                request,
            } => {
                let redacted = redact_secrets(&message);
                let audit_invocation =
                    if let (Some(response), Some(request)) = (&response, &request) {
                        record_audit(
                            metadata,
                            response,
                            request,
                            HarnessInvocationStatus::Failed,
                            Some(redacted.clone()),
                        )
                    } else {
                        None
                    };
                let invocation =
                    audit_invocation.unwrap_or_else(|| next_invocation(store, &step.id));
                let warning = format!("UI preview failed: {redacted}");
                self.record_git_step_ui_preview_warning(
                    store,
                    metadata,
                    step,
                    preview_id,
                    &snapshot_dir_rel,
                    &diff_digest,
                    invocation,
                    &warning,
                    crate::artifacts::TranscriptStatus::Failed,
                    &progress_text,
                    logs,
                )?;
                Ok(true)
            }
            crate::ui_preview_runner::UiPreviewExecutionResult::TimedOut => {
                let invocation = next_invocation(store, &step.id);
                let warning =
                    "UI preview timed out after 15 minutes; continuing without it".to_owned();
                self.record_git_step_ui_preview_warning(
                    store,
                    metadata,
                    step,
                    preview_id,
                    &snapshot_dir_rel,
                    &diff_digest,
                    invocation,
                    &warning,
                    crate::artifacts::TranscriptStatus::TimedOut,
                    &progress_text,
                    logs,
                )?;
                Ok(true)
            }
            crate::ui_preview_runner::UiPreviewExecutionResult::Cancelled => {
                let invocation = next_invocation(store, &step.id);
                upsert_git_ui_preview_transcript(
                    store,
                    metadata,
                    &step.id,
                    invocation,
                    crate::artifacts::TranscriptStatus::Cancelled,
                    &progress_text,
                )?;
                store.write_runtime_metadata_preserving_user_fields(metadata)?;
                Ok(false)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_git_step_ui_preview_warning(
        &self,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        step: &Step,
        preview_id: Uuid,
        snapshot_dir_rel: &str,
        diff_digest: &str,
        invocation: u32,
        warning: &str,
        status: crate::artifacts::TranscriptStatus,
        progress_text: &str,
        logs: &mut StepLogBuffer,
    ) -> Result<()> {
        if let Some(execution) = metadata
            .step_executions
            .iter_mut()
            .rev()
            .find(|execution| execution.step_id == step.id)
        {
            execution.ui_preview = Some(crate::artifacts::TaskUiPreviewRef {
                preview_id,
                snapshot_dir: snapshot_dir_rel.to_owned(),
                diff_digest: diff_digest.to_owned(),
                change_count: 0,
                summary: String::new(),
                cache_hit: false,
                warning: Some(warning.to_owned()),
            });
        }
        let aux_text = if progress_text.trim().is_empty() {
            warning
        } else {
            progress_text
        };
        upsert_git_ui_preview_transcript(store, metadata, &step.id, invocation, status, aux_text)?;
        if let Ok(step_meta) = metadata.step_mut(&step.id)
            && !step_meta.warnings.iter().any(|w| w == warning)
        {
            step_meta.warnings.push(warning.to_owned());
        }
        logs.push_stdout(&format!("warning: {warning}"));
        store.write_runtime_metadata_preserving_user_fields(metadata)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_git_tool_step<'a>(
        &'a self,
        step: &'a Step,
        graph: &'a WorkflowGraph,
        store: &'a ArtifactStore,
        metadata: &'a mut TaskMetadata,
        repo: &'a GitRepo,
        control: &'a TaskControl,
        options: &'a GraphExecutionOptions,
        cwd: &'a Utf8Path,
        process_cwd: &'a Utf8Path,
        tests_step_id: &'a str,
        test_commands: &'a [Vec<String>],
        resume_conflict_continuation: bool,
        resume_running_step: bool,
    ) -> Pin<Box<dyn Future<Output = Result<StepDisposition>> + Send + 'a>> {
        Box::pin(async move {
            let mut logs = StepLogBuffer::default();
            let attempt = metadata
                .step(&step.id)
                .map(|step| step.attempts)
                .unwrap_or(1);
            ensure_step_attempt_transcript_artifact(store, metadata, &step.id, attempt)?;
            let approved =
                match conflict_scope::continuation(store, metadata, step, cwd, repo, Phase::Git) {
                    Ok(Continuation::Approved) => true,
                    Ok(Continuation::Normal) => false,
                    Ok(Continuation::Replay(input)) => {
                        anyhow::ensure!(
                            fs::read(git_step_original_patch_path(store, step))? == input,
                            "Git replay input changed"
                        );
                        false
                    }
                    Err(error) => {
                        return Ok(StepDisposition::BlockedImmediate(format!("{error:#}")));
                    }
                };
            let resume_conflict_continuation = approved || resume_conflict_continuation;
            if resume_conflict_continuation {
                let (stdout, stderr) = store.read_logs(&step.id)?;
                logs.stdout = stdout;
                logs.stderr = stderr;
                logs.push_stdout(
                "git conflict resolution checkpoint accepted; continuing from resolved worktree",
            );
            }
            if store.final_patch_path().exists() {
                fs::remove_file(store.final_patch_path())?;
            }

            let mut resolved_conflicts = resume_conflict_continuation;
            let mut conflict_resolution_execution_sequence = resume_conflict_continuation
                .then(|| latest_conflict_resolution_execution_sequence(metadata, &step.id))
                .flatten();
            // Replaying an up-to-date worktree through git apply mutates its index and invalidates
            // a paused ACP commit-message permission fingerprint.
            let continuing_git_acp = !resume_conflict_continuation
                && resume_running_step
                && (crate::muse::Recovery::continuing(store, &step.id, process_cwd)?
                    || crate::harness_adapters::AcpRecovery::continues_in_workspace(
                        store,
                        &step.id,
                        process_cwd,
                    )?)
                && GitRepo::head_sha_at(cwd)? == repo.head_sha()?;
            if !resume_conflict_continuation && !continuing_git_acp {
                let mut replay = PatchReplay::load(store, metadata, step, cwd)?;
                let saved_patch = metadata
                    .step(&step.id)
                    .and_then(|s| s.retry_state.git_retry_patch);
                let original_patch_path = if let Some(sequence) = saved_patch {
                    let execution = metadata
                        .execution(sequence)
                        .filter(|e| e.step_id == step.id)
                        .context(
                            "Git retry patch execution changed. Restore the original execution.",
                        )?;
                    let path = store
                        .root()
                        .join(&execution.execution_dir)
                        .join("original.patch");
                    anyhow::ensure!(
                        path.is_file(),
                        "Git retry needs the saved patch at {path}. Restore it before retrying."
                    );
                    path
                } else {
                    git_step_original_patch_path(store, step)
                };
                let resume_resolver = replay.pending.is_some()
                    || (resume_running_step
                        && (crate::muse::Recovery::continuing(
                            store,
                            &format!("{}_conflict_resolution", step.id),
                            process_cwd,
                        )? || crate::harness_adapters::AcpRecovery::continues_invocation(
                            store,
                            &step.id,
                            &format!("{}_conflict_resolution", step.id),
                            process_cwd,
                        )?));
                let interrupted_replay = resume_running_step
                    && original_patch_path.starts_with(store.latest_execution(&step.id)?.root());
                let original_patch_path = if resume_resolver
                    || conflict_scope::active(metadata, &step.id)
                {
                    anyhow::ensure!(
                        original_patch_path.is_file(),
                        "missing original patch for paused Git conflict"
                    );
                    Some(original_patch_path)
                } else if original_patch_path.is_file()
                    && (saved_patch.is_some()
                        || interrupted_replay
                        || options.recover_original_patch_step.as_deref() == Some(step.id.as_str()))
                {
                    logs.push_stdout(&format!(
                        "git step recovery: replaying saved original patch {}",
                        original_patch_path
                    ));
                    Some(original_patch_path)
                } else {
                    anyhow::ensure!(
                        GitRepo::conflicted_paths_at(cwd)?.is_empty(),
                        "Cannot capture an original patch from an unmerged worktree"
                    );
                    let original_patch = GitRepo::diff_binary(cwd)?;
                    store
                        .write_execution_patch_file(&step.id, "original.patch", &original_patch)?
                        .map(|relative| store.root().join(relative))
                };
                let touched_paths = original_patch_path
                    .as_ref()
                    .map(|patch_path| GitRepo::patch_touched_paths(patch_path))
                    .transpose()?
                    .unwrap_or_default();
                anyhow::ensure!(
                    !resume_resolver || replay.pending.is_some(),
                    "missing saved conflict recovery information"
                );
                let original_patch = original_patch_path
                    .as_deref()
                    .map(|path| {
                        fs::read(path).with_context(|| format!("reading original Git patch {path}"))
                    })
                    .transpose()?;

                loop {
                    let target_head = replay.prepare_worktree(
                        repo,
                        cwd,
                        process_cwd,
                        options,
                        &mut logs,
                        "git patch replay",
                    )?;
                    let Some(patch_path) = original_patch_path.as_ref() else {
                        break;
                    };
                    let (apply, conflicts) = replay.apply(
                        cwd,
                        &target_head,
                        ReplayPatch::File(patch_path),
                        &touched_paths,
                    )?;
                    logs.push_git_output(&apply);
                    let apply_log_text = git_command_output_text(&apply);
                    if apply.success {
                        record_step_auxiliary_text(
                            store,
                            metadata,
                            &step.id,
                            "git_apply.log",
                            &apply_log_text,
                            StepAuxiliaryArtifactKind::Log,
                        )?;
                        if let Err(error) =
                            validate_workflow_conflict_resolution(cwd, &target_head, &touched_paths)
                        {
                            store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                            return Ok(StepDisposition::Blocked(format!("{error:#}")));
                        }
                        if let Some(actual) = target_head_changed(repo, &target_head)? {
                            let message = format!(
                                "target HEAD changed from {target_head} to {actual} during git patch replay"
                            );
                            if retry_available(
                                metadata,
                                step,
                                RetryCounter::GitPatchReplayStaleHead,
                            )? {
                                logs.push_stdout(&format!("{message}; replaying against new HEAD"));
                                consume_retry(
                                    store,
                                    metadata,
                                    step,
                                    RetryCounter::GitPatchReplayStaleHead,
                                )?;
                                continue;
                            }
                            store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                            return Ok(StepDisposition::Blocked(format!(
                                "{message}; retry limit exceeded"
                            )));
                        }
                        conflict_scope::finish(store, metadata, step)?;
                        break;
                    }

                    logs.flush_attempt_transcript(store, &step.id, attempt)?;
                    if conflicts.is_empty() {
                        record_step_auxiliary_text(
                            store,
                            metadata,
                            &step.id,
                            "git_apply.log",
                            &apply_log_text,
                            StepAuxiliaryArtifactKind::Log,
                        )?;
                        store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                        return Ok(StepDisposition::Blocked(format!(
                            "git patch replay failed: {}",
                            apply.stderr.trim()
                        )));
                    }

                    let outcome = self
                        .run_git_conflict_resolution(
                            step,
                            graph,
                            store,
                            metadata,
                            cwd,
                            process_cwd,
                            &target_head,
                            &conflicts,
                            &touched_paths,
                            original_patch.as_deref(),
                            &apply.stderr,
                            Some(ConflictResolutionTextArtifact {
                                file_name: "git_apply.log",
                                text: apply_log_text,
                                kind: StepAuxiliaryArtifactKind::Log,
                            }),
                            control,
                            options,
                        )
                        .await?;
                    conflict_resolution_execution_sequence = Some(outcome.execution_sequence);
                    logs.push_response(&outcome.response);
                    if !outcome.resolution.resolved {
                        if let Some(blocker) = outcome.resolution.blocker.as_ref()
                            && blocker.kind == ConflictBlockerKind::IntentAmbiguity
                        {
                            let question = blocker
                                .question
                                .clone()
                                .expect("validated intent ambiguity question");
                            store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                            return queue_user_question(
                                store,
                                metadata,
                                step,
                                question,
                                UserQuestionPresentation::Question,
                            );
                        }
                        store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                        return Ok(StepDisposition::Blocked(format!(
                            "conflict-resolution harness reported unresolved conflicts: {}",
                            outcome.resolution.summary
                        )));
                    }
                    if let Err(error) = validate_resolved_index(cwd, &target_head) {
                        store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                        return Ok(StepDisposition::Blocked(format!("{error:#}")));
                    }
                    if let Some(actual) = target_head_changed(repo, &target_head)? {
                        let message = format!(
                            "target HEAD changed from {target_head} to {actual} during conflict resolution"
                        );
                        if retry_available(metadata, step, RetryCounter::GitPatchReplayStaleHead)? {
                            replay.clear_pending()?;
                            logs.push_stdout(&format!("{message}; replaying against new HEAD"));
                            consume_retry(
                                store,
                                metadata,
                                step,
                                RetryCounter::GitPatchReplayStaleHead,
                            )?;
                            continue;
                        }
                        store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                        return Ok(StepDisposition::Blocked(format!(
                            "{message}; retry limit exceeded"
                        )));
                    }
                    store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                    match conflict_scope::propose(
                        store,
                        metadata,
                        step,
                        cwd,
                        Phase::Git,
                        &target_head,
                        original_patch
                            .as_deref()
                            .context("missing Git resolver input")?,
                        &conflicts,
                        &outcome.resolution.summary,
                        outcome.execution_sequence,
                    ) {
                        Ok(true) => return Ok(StepDisposition::WaitingForUser),
                        Ok(false) => replay.clear_pending()?,
                        Err(error) => {
                            return Ok(StepDisposition::BlockedImmediate(format!("{error:#}")));
                        }
                    }
                    conflict_scope::finish(store, metadata, step)?;
                    resolved_conflicts = true;
                    if control
                        .decision(&metadata.workflow_id, step, &options.run_options)
                        .automation
                        == StepAutomationMode::Manual
                    {
                        record_git_conflict_resolution_checkpoint(
                            store,
                            metadata,
                            step,
                            cwd,
                            &outcome.resolution,
                            &conflicts,
                        )?;
                        store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                        return queue_user_question(
                            store,
                            metadata,
                            step,
                            "Conflict resolution completed. Continue or stop the workflow."
                                .to_owned(),
                            UserQuestionPresentation::GitConflictResolution {
                                step: step.id.clone(),
                            },
                        );
                    }
                    break;
                }
            }

            if resolved_conflicts {
                logs.flush_attempt_transcript(store, &step.id, attempt)?;
                let tests = run_test_commands(
                    process_cwd,
                    test_commands,
                    &control.cancellation_token,
                    &options.project_environment,
                    TestRunOptions::workflow(step_timeout_or_default(step)),
                    test_progress_recorder(store, control, &step.id, attempt)?,
                )
                .await?;
                logs.push_tests(&tests);
                logs.flush_attempt_transcript(store, &step.id, attempt)?;
                if let Some(sequence) = conflict_resolution_execution_sequence {
                    record_conflict_resolution_json_artifact(
                        store,
                        metadata,
                        &step.id,
                        sequence,
                        GIT_POST_CONFLICT_TESTS_FILE,
                        &tests,
                        StepAuxiliaryArtifactKind::Output,
                    )?;
                } else {
                    record_step_auxiliary_json(
                        store,
                        metadata,
                        &step.id,
                        GIT_POST_CONFLICT_TESTS_FILE,
                        &tests,
                        StepAuxiliaryArtifactKind::Output,
                    )?;
                }
                if !tests.passed {
                    conflict_scope::finish(store, metadata, step)?;
                    store.write_logs(&step.id, &logs.stdout, &logs.stderr)?;
                    return handle_post_conflict_failed_tests(
                        graph,
                        store,
                        metadata,
                        (control, &options.run_options),
                        cwd,
                        tests_step_id,
                        &tests,
                    );
                }
            }

            let base_prompt = render_prompt(step, graph, store)?;
            let prompt = if resume_running_step {
                persisted_prompt_for_resumed_structured_retry(store, metadata, step, &base_prompt)?
                    .unwrap_or(base_prompt)
            } else {
                base_prompt
            };
            store.write_prompt(&step.id, &prompt)?;
            logs.flush_attempt_transcript(store, &step.id, attempt)?;
            logs.flush_logs(store, &step.id)?;
            let message = self
                .run_git_commit_message(
                    step,
                    store,
                    metadata,
                    cwd,
                    process_cwd,
                    prompt,
                    control,
                    options,
                    &mut logs,
                )
                .await?;
            let Some(message) = message else {
                return Ok(StepDisposition::Stopped);
            };
            validate_commit_message(&message)?;

            if let Err(error) = conflict_scope::validate_git_capture(store, metadata, step, cwd) {
                return Ok(StepDisposition::BlockedImmediate(format!("{error:#}")));
            }
            let (patch, changed_files) = GitRepo::capture_worktree_changes(cwd)?;
            validate_changed_files_for_step(step, &changed_files)
                .with_context(|| "validating final git patch scope")?;
            let patch_rel = store.write_patch_artifacts(&step.id, &patch)?;
            metadata.step_mut(&step.id)?.patch = patch_rel;
            metadata.step_mut(&step.id)?.retry_state.git_retry_patch = None;
            conflict_scope::finish(store, metadata, step)?;
            logs.flush_logs(store, &step.id)?;

            // PR UI preview: after the commit message and final patch are
            // captured, preview the exact final patch so PR delivery can
            // embed captured images without another harness call.
            if !patch.is_empty()
                && let Ok(head_sha) = GitRepo::head_sha_at(cwd)
                && !head_sha.is_empty()
            {
                let effective_options = metadata
                    .runtime_options
                    .as_ref()
                    .unwrap_or(&options.run_options);
                match should_run_pr_ui_preview_in_git_step(
                    &options.storage_base,
                    metadata,
                    effective_options,
                ) {
                    Ok(true) => {
                        let proceed = self
                            .run_git_step_pr_ui_preview(
                                step, store, metadata, cwd, &head_sha, &patch, control, options,
                                &mut logs,
                            )
                            .await?;
                        if !proceed {
                            logs.flush_logs(store, &step.id)?;
                            return Ok(StepDisposition::Stopped);
                        }
                    }
                    Ok(false) => {}
                    Err(error) => {
                        logs.push_stdout(&format!(
                            "warning: PR UI preview skipped: {}",
                            redact_secrets(&format!("{error:#}"))
                        ));
                    }
                }
            }

            let output = HarnessOutput::Json(serde_json::to_value(message)?);
            complete_step(store, metadata, step, &output)?;
            if resume_conflict_continuation {
                return Ok(StepDisposition::Continue);
            }
            let decision = control.decision(&metadata.workflow_id, step, &options.run_options);
            let mut automatic_review_reworks = 0;
            handle_completed_step(
                step,
                graph,
                store,
                metadata,
                &output,
                decision,
                &mut automatic_review_reworks,
            )
        })
    }

    fn append_conflict_question_answers(
        source_context: &mut String,
        store: &ArtifactStore,
        step_id: &str,
    ) -> Result<()> {
        let answers = store
            .step_user_answers(step_id)?
            .into_iter()
            .filter(|answer| {
                answer.kind.replays_to_prompt()
                    || answer.kind == StepUserAnswerKind::ResolverClarification
            })
            .collect::<Vec<_>>();
        if answers.is_empty() {
            return Ok(());
        }
        source_context.push_str("\nResolved user answers (authoritative):");
        for answer in answers {
            let answer_json = serde_json::to_string(&answer.answer)?;
            let _ = write!(
                source_context,
                "\n- Question: {}\n  Answer: {}",
                answer.question.trim(),
                answer_json
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_worktree_refresh_conflict_resolution(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        target_head: &str,
        conflicts: &[String],
        touched_paths: &BTreeSet<String>,
        task_patch: &[u8],
        apply_stderr: &str,
        apply_log: Option<ConflictResolutionTextArtifact>,
        control: &TaskControl,
        options: &GraphExecutionOptions,
    ) -> Result<ConflictResolutionHarnessOutcome> {
        let task_context = task_conflict_context(
            store,
            metadata,
            Some(graph),
            touched_paths,
            Some(task_patch),
        );
        let mut source_context = format!("Workflow lifecycle refresh before step: {}", step.id);
        Self::append_conflict_question_answers(&mut source_context, store, &step.id)?;
        let prompt_values = conflict_resolution_prompt_values(
            cwd,
            ConflictResolutionPromptInput {
                title: "Resolve git apply conflicts while refreshing this Forgra workflow task worktree.",
                scope: &conflict_scope::scope(store, metadata, step)?,
                source_context: Some(&source_context),
                task_context: Some(&task_context),
                target_head,
                conflicted_paths: conflicts,
                git_output: &redact_secrets(apply_stderr),
            },
        )?;
        self.run_conflict_resolution_harness(
            store,
            metadata,
            &step.id,
            format!("{}_worktree_refresh_conflict_resolution", step.id),
            prompt_values,
            conflicts,
            cwd,
            process_cwd,
            control,
            options,
            "running git_conflict_resolution harness for lifecycle worktree refresh",
            apply_log,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_implement_preflight_conflict_resolution(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        target_head: &str,
        conflicts: &[String],
        touched_paths: &BTreeSet<String>,
        task_patch: &[u8],
        apply_stderr: &str,
        apply_log: Option<ConflictResolutionTextArtifact>,
        control: &TaskControl,
        options: &GraphExecutionOptions,
    ) -> Result<ConflictResolutionHarnessOutcome> {
        let task_context = task_conflict_context(
            store,
            metadata,
            Some(graph),
            touched_paths,
            Some(task_patch),
        );
        let mut source_context = format!("Workflow implement preflight step: {}", step.id);
        Self::append_conflict_question_answers(&mut source_context, store, &step.id)?;
        let prompt_values = conflict_resolution_prompt_values(
            cwd,
            ConflictResolutionPromptInput {
                title: "Resolve git apply conflicts before this Forgra workflow implement step runs.",
                scope: &conflict_scope::scope(store, metadata, step)?,
                source_context: Some(&source_context),
                task_context: Some(&task_context),
                target_head,
                conflicted_paths: conflicts,
                git_output: &redact_secrets(apply_stderr),
            },
        )?;
        self.run_conflict_resolution_harness(
            store,
            metadata,
            &step.id,
            format!("{}_preflight_conflict_resolution", step.id),
            prompt_values,
            conflicts,
            cwd,
            process_cwd,
            control,
            options,
            "running git_conflict_resolution harness for implement preflight",
            apply_log,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_git_conflict_resolution(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        target_head: &str,
        conflicts: &[String],
        touched_paths: &BTreeSet<String>,
        task_patch: Option<&[u8]>,
        apply_stderr: &str,
        apply_log: Option<ConflictResolutionTextArtifact>,
        control: &TaskControl,
        options: &GraphExecutionOptions,
    ) -> Result<ConflictResolutionHarnessOutcome> {
        let task_context =
            task_conflict_context(store, metadata, Some(graph), touched_paths, task_patch);
        let mut source_context = format!("Workflow git step: {}", step.id);
        Self::append_conflict_question_answers(&mut source_context, store, &step.id)?;
        let prompt_values = conflict_resolution_prompt_values(
            cwd,
            ConflictResolutionPromptInput {
                title: "Resolve the git apply conflicts for this Forgra workflow git step.",
                scope: &conflict_scope::scope(store, metadata, step)?,
                source_context: Some(&source_context),
                task_context: Some(&task_context),
                target_head,
                conflicted_paths: conflicts,
                git_output: &redact_secrets(apply_stderr),
            },
        )?;
        self.run_conflict_resolution_harness(
            store,
            metadata,
            &step.id,
            format!("{}_conflict_resolution", step.id),
            prompt_values,
            conflicts,
            cwd,
            process_cwd,
            control,
            options,
            "running git_conflict_resolution harness for git step",
            apply_log,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_audited_harness_request(
        &self,
        request: HarnessRequest,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        parent_step_id: &str,
        transcript_step_id: &str,
        transcript_attempt: u32,
        control: &TaskControl,
        stream_capture: &mut TranscriptStreamCapture,
    ) -> Result<HarnessResponse> {
        self.execute_audited_harness_request_inner(
            request,
            store,
            AuditedMetadataSink::Direct(metadata),
            parent_step_id,
            transcript_step_id,
            transcript_attempt,
            control,
            stream_capture,
        )
        .await
    }

    /// Coordinated variant of `execute_audited_harness_request` for the
    /// isolated Plan auxiliary invocations. Every metadata/audit mutation
    /// goes through the coordinator lock (never held across `.await`), the
    /// request runs under the shared sibling cancellation token, and
    /// provider rate limits return a structured
    /// [`CoordinatedRateLimitStop`] instead of stopping the step in place,
    /// so `finish_plan` can cancel the sibling, await both branches, and
    /// stop the step exactly once.
    #[allow(clippy::too_many_arguments)]
    async fn execute_audited_harness_request_coordinated(
        &self,
        request: HarnessRequest,
        store: &ArtifactStore,
        coordinator: &PlanAuxiliaryCoordinator,
        parent_step_id: &str,
        transcript_step_id: &str,
        transcript_attempt: u32,
        control: &TaskControl,
        skip_preflight_rate_limit: bool,
        stream_capture: &mut TranscriptStreamCapture,
    ) -> Result<HarnessResponse> {
        self.execute_audited_harness_request_inner(
            request,
            store,
            AuditedMetadataSink::Coordinated {
                coordinator,
                skip_preflight_rate_limit,
            },
            parent_step_id,
            transcript_step_id,
            transcript_attempt,
            control,
            stream_capture,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_audited_harness_request_inner(
        &self,
        mut request: HarnessRequest,
        store: &ArtifactStore,
        mut sink: AuditedMetadataSink<'_>,
        parent_step_id: &str,
        transcript_step_id: &str,
        transcript_attempt: u32,
        control: &TaskControl,
        stream_capture: &mut TranscriptStreamCapture,
    ) -> Result<HarnessResponse> {
        let invocation_step_id = request.step_id.clone();
        let request_harness = request.harness;
        let worktree = request.execution.workspace.workspace_writable_root.clone();
        match &mut sink {
            AuditedMetadataSink::Direct(metadata) => {
                self.stop_if_provider_rate_limited(
                    ProviderRateLimitRequest {
                        harness: request.harness,
                        harness_role: request.harness_role,
                        step_id: request.step_id.clone(),
                        cwd: request.cwd.clone(),
                        codex_process_owner: request
                            .execution
                            .workspace
                            .codex_process_owner
                            .clone(),
                        project_environment: request
                            .execution
                            .workspace
                            .project_environment
                            .clone(),
                        model: request.options.model.clone(),
                    },
                    store,
                    metadata,
                    parent_step_id,
                    worktree.as_deref(),
                )
                .await?;
            }
            AuditedMetadataSink::Coordinated {
                coordinator,
                skip_preflight_rate_limit,
            } => {
                request.execution.control.cancellation_token = coordinator.sibling_cancel.clone();
                if !*skip_preflight_rate_limit {
                    let check_request = ProviderRateLimitRequest {
                        harness: request.harness,
                        harness_role: request.harness_role,
                        step_id: request.step_id.clone(),
                        cwd: request.cwd.clone(),
                        codex_process_owner: request
                            .execution
                            .workspace
                            .codex_process_owner
                            .clone(),
                        project_environment: request
                            .execution
                            .workspace
                            .project_environment
                            .clone(),
                        model: request.options.model.clone(),
                    };
                    let check = tokio::select! {
                        biased;
                        _ = coordinator.sibling_cancel.cancelled() => {
                            return Err(anyhow!("cancelled during Plan auxiliary request"));
                        }
                        check = self.rate_limit_reader.check(check_request) => check,
                    };
                    if let Some(details) = check.reached_details() {
                        let details = details.clone();
                        coordinator.trigger_hard_stop();
                        return Err(anyhow::Error::new(CoordinatedRateLimitStop {
                            harness: request_harness,
                            details,
                        }));
                    }
                }
            }
        }
        let interactive =
            !crate::harness_adapters::is_isolated_plan_auxiliary_invocation(&request.step_id);
        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
        request.execution.output.event_sender = Some(event_sender);
        let (live_sender, live_receiver) = std::sync::mpsc::channel();
        if interactive && control.live_answer_receiver.is_some() {
            request.execution.control.live_answer_receiver =
                Some(Arc::new(std::sync::Mutex::new(live_receiver)));
        }
        let invocation_index = sink.with_metadata(|metadata| {
            begin_harness_invocation_audit(store, metadata, parent_step_id, &request)
        })?;
        if interactive {
            sink.with_metadata(|metadata| {
                request.execution.control.steering = control.steering_for(
                    store,
                    metadata,
                    transcript_step_id,
                    transcript_attempt,
                    invocation_index,
                );
                Ok(())
            })?;
        }
        if transcript_step_id != parent_step_id {
            sink.with_metadata(|metadata| {
                let destination = metadata
                    .step_execution(transcript_step_id, transcript_attempt)
                    .context("missing transcript destination")?
                    .sequence;
                metadata
                    .step_executions
                    .iter_mut()
                    .rev()
                    .find(|e| e.step_id == parent_step_id)
                    .context("missing invocation owner")?
                    .transcript_routes
                    .push((invocation_index, destination));
                store.write_runtime_metadata_preserving_user_fields(metadata)
            })?;
        }
        let _live_usage = sink.with_metadata(|metadata| {
            Ok(register_live_acp_usage(
                control,
                metadata,
                parent_step_id,
                invocation_index,
                &mut request,
            ))
        })?;
        let idle_recovery_notes = request.execution.idle_recovery_notes_handle();
        let approval = request.execution.output.track_approval();
        let mut stream_formatter = CodexJsonlDisplayFormatter::for_harness(request.harness);
        let usage_persisted = track_acp_usage_persistence(&mut request);
        let response = async {
            self.adapters.execute(request).await.map_err(|error| {
                if interactive {
                    error
                } else {
                    difficulty::ProviderError(error).into()
                }
            })
        };
        tokio::pin!(response);
        let mut live_sender = Some(live_sender);
        let mut pending_live_question: Option<PendingLiveHarnessQuestion> = None;
        let mut cancelled_during_live_question = false;
        let mut events_open = true;
        let mut event_batcher = HarnessStreamBatcher::default();
        let coordinator = sink.coordinator();
        let abort_on_event_error =
            |sink: &mut AuditedMetadataSink<'_>,
             event_batcher: &mut HarnessStreamBatcher,
             pending_live_question: &mut Option<PendingLiveHarnessQuestion>,
             error: anyhow::Error|
             -> anyhow::Error {
                let flush_res = sink
                    .with_metadata(|metadata| event_batcher.flush_pending_usage(store, metadata));
                if let Some(pending) = pending_live_question.take() {
                    let _ = pending.close(store, control, transcript_step_id, transcript_attempt);
                }
                let audit_err: Result<HarnessResponse> = Err(anyhow!("{error:#}"));
                let audit_res = sink.with_metadata(|metadata| {
                    finish_harness_invocation_audit_for_result(
                        store,
                        metadata,
                        parent_step_id,
                        invocation_index,
                        &audit_err,
                        &approval,
                        idle_recovery_notes.snapshot(),
                    )
                });
                if let Some(coordinator) = coordinator {
                    coordinator.clear_rate_limit(invocation_index, control);
                }
                if error.is::<difficulty::ProviderError>() {
                    if let Err(store_error) = flush_res {
                        return store_error;
                    }
                    if let Err(store_error) = audit_res {
                        return store_error;
                    }
                }
                error
            };

        loop {
            tokio::select! {
                result = &mut response => {
                    let result = normalize_live_question_cancellation(
                        result,
                        cancelled_during_live_question,
                    );
                    while let Ok(event) = event_receiver.try_recv() {
                        if let Err(error) = sink.with_metadata(|metadata| {
                            record_harness_invocation_event(
                                store,
                                metadata,
                                parent_step_id,
                                &invocation_step_id,
                                invocation_index,
                                transcript_step_id,
                                transcript_attempt,
                                control,
                                usage_persisted.as_ref(),
                                event,
                                stream_capture,
                                &mut stream_formatter,
                                &mut event_batcher,
                                coordinator,
                            )
                        }) {
                            return Err(abort_on_event_error(
                                &mut sink,
                                &mut event_batcher,
                                &mut pending_live_question,
                                error,
                            ));
                        }
                    }
                    flush_harness_event_formatter(
                        store,
                        control,
                        transcript_step_id,
                        transcript_attempt,
                        stream_capture,
                        &mut stream_formatter,
                        &mut event_batcher,
                    )?;
                    flush_harness_event_batcher(
                        store,
                        control,
                        transcript_step_id,
                        transcript_attempt,
                        stream_capture,
                        &mut event_batcher,
                    )?;
                    sink.with_metadata(|metadata| {
                        event_batcher.flush_pending_usage(store, metadata)
                    })?;
                    if let Some(pending) = pending_live_question.take() {
                        pending.close(store, control, transcript_step_id, transcript_attempt)?;
                    }
                    sink.with_metadata(|metadata| {
                        finish_harness_invocation_audit_for_result(
                            store,
                            metadata,
                            parent_step_id,
                            invocation_index,
                            &result,
                            &approval,
                            idle_recovery_notes.snapshot(),
                        )
                    })?;
                    if let Some(coordinator) = coordinator {
                        coordinator.clear_rate_limit(invocation_index, control);
                    }
                    return match sink {
                        AuditedMetadataSink::Direct(metadata) => self
                            .convert_provider_rate_limit_error(
                                request_harness,
                                store,
                                metadata,
                                parent_step_id,
                                worktree.as_deref(),
                                result,
                            ),
                        AuditedMetadataSink::Coordinated { coordinator, .. } => match result {
                            Err(error) => {
                                if let Some(details) =
                                    provider_rate_limit_error_details(request_harness, &error)
                                {
                                    coordinator.trigger_hard_stop();
                                    Err(anyhow::Error::new(CoordinatedRateLimitStop {
                                        harness: request_harness,
                                        details,
                                    }))
                                } else {
                                    Err(error)
                                }
                            }
                            ok => ok,
                        },
                    };
                }
                _ = control.cancellation_token.cancelled(), if pending_live_question.is_some() => {
                    if let Some(pending) = pending_live_question.take() {
                        flush_harness_event_batcher(
                            store, control, transcript_step_id, transcript_attempt, stream_capture, &mut event_batcher,
                        )?;
                        sink.with_metadata(|metadata| {
                            event_batcher.flush_pending_usage(store, metadata)
                        })?;
                        pending.close(store, control, transcript_step_id, transcript_attempt)?;
                        if !pending.batch.first.kind.correlated() {
                            live_sender.take();
                        }
                    }
                    cancelled_during_live_question = true;
                }
                live_answer = receive_live_harness_answer(control, pending_live_question.as_ref()), if pending_live_question.is_some() => {
                    let Some(answer) = live_answer? else {
                        // Close the adapter channel so the invocation audit finishes normally.
                        pending_live_question.take();
                        live_sender.take();
                        continue;
                    };
                    let matches = pending_live_question.as_ref().is_some_and(|pending| pending.matches_answer(&answer));
                    if !matches {
                        continue;
                    }
                    let pending = pending_live_question.take().expect("pending live question");
                    flush_harness_event_batcher(
                        store, control, transcript_step_id, transcript_attempt, stream_capture, &mut event_batcher,
                    )?;
                    let sender = live_sender
                        .as_ref()
                        .ok_or_else(|| anyhow!("live harness answer receiver closed"))?;
                    pending_live_question = sink.with_metadata(|metadata| {
                        complete_live_harness_question(
                            store,
                            metadata,
                            control,
                            pending,
                            transcript_step_id,
                            transcript_attempt,
                            answer,
                            stream_capture,
                            sender,
                        )
                    })?;
                }
                _ = async {
                    if let Some(deadline) = event_batcher.flush_deadline() {
                        tokio::time::sleep_until(deadline).await;
                    }
                }, if event_batcher.has_pending() => {
                    flush_due_harness_event_batcher(
                        store,
                        control,
                        transcript_step_id,
                        transcript_attempt,
                        stream_capture,
                        &mut event_batcher,
                    )?;
                    sink.with_metadata(|metadata| {
                        event_batcher.flush_due_usage(store, metadata)
                    })?;
                }
                event = event_receiver.recv(), if events_open => {
                    let Some(event) = event else {
                        flush_harness_event_formatter(
                            store,
                            control,
                            transcript_step_id,
                            transcript_attempt,
                            stream_capture,
                            &mut stream_formatter,
                            &mut event_batcher,
                        )?;
                        flush_harness_event_batcher(
                            store,
                            control,
                            transcript_step_id,
                            transcript_attempt,
                            stream_capture,
                            &mut event_batcher,
                        )?;
                        events_open = false;
                        continue;
                    };
                    if let HarnessStreamEvent::UserQuestion { batch, .. } = &event
                        && interactive
                        && request_harness.uses_provider_defaults()
                    {
                        sink.with_metadata(|metadata| {
                            event_batcher.flush_pending_usage(store, metadata)
                        })?;
                        let pending = sink.with_metadata(|metadata| {
                            let step = metadata
                                .runtime_graph()
                                .as_ref()
                                .and_then(|graph| graph.step(parent_step_id))
                                .context("Missing parent step for ACP question")?
                                .clone();
                            start_live_harness_question(
                                store,
                                metadata,
                                &step,
                                control,
                                (invocation_step_id != step.id).then_some(invocation_step_id.as_str()),
                                transcript_step_id,
                                transcript_attempt,
                                batch.clone(),
                                stream_capture,
                                &mut stream_formatter,
                                &mut event_batcher,
                            )
                        })?;
                        pending_live_question = Some(pending);
                        continue;
                    }
                    if let Err(error) = sink.with_metadata(|metadata| {
                        record_harness_invocation_event(
                            store,
                            metadata,
                            parent_step_id,
                            &invocation_step_id,
                            invocation_index,
                            transcript_step_id,
                            transcript_attempt,
                            control,
                            usage_persisted.as_ref(),
                            event,
                            stream_capture,
                            &mut stream_formatter,
                            &mut event_batcher,
                            coordinator,
                        )
                    }) {
                        return Err(abort_on_event_error(
                            &mut sink,
                            &mut event_batcher,
                            &mut pending_live_question,
                            error,
                        ));
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_conflict_resolution_harness(
        &self,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        parent_step_id: &str,
        step_id: String,
        prompt_values: PromptValues,
        original_conflicts: &[String],
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        control: &TaskControl,
        options: &GraphExecutionOptions,
        context: &'static str,
        apply_log: Option<ConflictResolutionTextArtifact>,
    ) -> Result<ConflictResolutionHarnessOutcome> {
        let catalog = PromptCatalog::load_for_target(&metadata.target)?;
        let prompt = catalog.render(
            "callsite.task.conflict_resolution",
            metadata.prompt_snapshot.as_deref(),
            &prompt_values,
        )?;
        let authoritative_prompt = prompt.clone();
        let (transcript_step_id, transcript_attempt, execution_sequence) =
            begin_conflict_resolution_execution(store, metadata, parent_step_id)?;
        let images = crate::tui::image_history::ImageStore::execution(
            store,
            &transcript_step_id,
            execution_sequence,
        )?;
        if let Some(apply_log) = apply_log {
            record_conflict_resolution_text_artifact(
                store,
                metadata,
                parent_step_id,
                &transcript_step_id,
                transcript_attempt,
                execution_sequence,
                apply_log.file_name,
                &apply_log.text,
                apply_log.kind,
            )?;
        }
        record_conflict_resolution_prompt_artifact(
            store,
            metadata,
            parent_step_id,
            execution_sequence,
            &prompt,
        )?;
        let mut repaired = false;
        let mut prompt = prompt;
        loop {
            let mut fresh = options.clone();
            fresh
                .refresh(store, metadata)
                .context(crate::harness_adapters::approval::ApprovalStop)?;
            let options = &fresh;
            let mut profile = resolved_role_profile(
                HarnessRole::ConflictResolution,
                &options.run_options,
                &options.harness_config,
                &options.model_catalog,
            );
            let mut selection = explain_base(
                &step_id,
                Some(HarnessRole::ConflictResolution),
                &options.run_options,
                &configured_role_profile(
                    HarnessRole::ConflictResolution,
                    &options.run_options,
                    &options.harness_config,
                ),
                &profile,
                options.harness_config.model_preset,
            );

            if let Some(audit) = options
                .continuation(store, metadata, parent_step_id, &step_id, process_cwd)
                .context(crate::harness_adapters::approval::ApprovalStop)?
            {
                restore_invocation_profile(&audit, &mut profile, &mut selection);
            }
            let schema = crate::structured_output::normalize_schema(serde_json::to_value(
                schema_for!(ConflictResolutionResult),
            )?)?;
            let attempt = metadata
                .step(parent_step_id)
                .map(|step| step.attempts)
                .unwrap_or_default();
            let muse = crate::muse::Recovery::task(
                profile.harness,
                store,
                &step_id,
                options.retry_step.as_deref() == Some(parent_step_id),
            );
            let mut request = HarnessRequest {
                harness: profile.harness,
                harness_role: Some(HarnessRole::ConflictResolution),
                step_id: step_id.clone(),
                skill: None,
                skill_source: None,
                prompt: prompt.clone(),
                image_attachments: Vec::new(),
                cwd: process_cwd.to_path_buf(),
                output_schema: schema.clone(),
                output_format: StepArtifactFormat::Json,
                timeout: Duration::ZERO,
                mode: StepMode::Mutating,
                permission: PermissionPosture::WorkspaceWrite,
                options: profile.harness_options(),
                execution: HarnessExecution::new(
                    HarnessExecutionControl::new(control.cancellation_token.clone(), attempt)
                        .with_question_auto_answer(options.run_options.question_auto_answer),
                    HarnessExecutionOutput::default(),
                    HarnessExecutionWorkspace::new(
                        options.codex_process_owner.clone(),
                        Some(cwd.to_path_buf()),
                        options.project_environment.clone(),
                    )
                    .with_muse(muse)
                    .with_acp_recovery(crate::harness_adapters::AcpRecovery::for_harness(
                        profile.harness,
                        store,
                        parent_step_id,
                        options.retry_step.as_deref(),
                    )?)
                    .with_catalog_root(&options.catalog_root)
                    .with_prompt_snapshot(metadata.prompt_snapshot.clone()),
                ),
            };
            request.execution.output.selection = Some(Box::new(selection));
            request.execution.output.images = Some(images.clone());
            if request.harness.real_kind() == HarnessKind::Muse {
                request.execution.output.muse_validation = Some(Arc::new(
                    MuseValidation::Resolver(original_conflicts.to_vec()),
                ));
            }
            let mut stream_capture = transcript_stream_capture_for_attempt(
                store,
                &transcript_step_id,
                transcript_attempt,
            )?;
            let mut response = self
                .execute_audited_harness_request(
                    request.clone(),
                    store,
                    metadata,
                    parent_step_id,
                    &transcript_step_id,
                    transcript_attempt,
                    control,
                    &mut stream_capture,
                )
                .await
                .with_context(|| context)?;
            append_response_transcript_segments_if_not_streamed(
                store,
                &transcript_step_id,
                transcript_attempt,
                &stream_capture,
                &response,
            )?;
            if let Some(final_prompt) = response.final_prompt.as_deref() {
                record_conflict_resolution_prompt_artifact(
                    store,
                    metadata,
                    parent_step_id,
                    execution_sequence,
                    final_prompt,
                )?;
            }
            if let Some(question) = response.user_question {
                return Err(crate::structured_output::PendingHarnessQuestion {
                    question,
                    invocation: request.step_id.clone(),
                }
                .into());
            }
            let mut events = Vec::new();
            let validated = (|| -> Result<(Value, ConflictResolutionResult)> {
                let mut value = response
                    .output
                    .as_ref()
                    .and_then(HarnessOutput::json)
                    .cloned()
                    .ok_or_else(|| anyhow!("conflict-resolution harness did not return JSON"))?;
                validate_resolver_output(&value, &schema, original_conflicts)?;
                if !images.take_prepared() {
                    images.prose(&mut value, &mut events);
                }
                let parsed = validate_resolver_output(&value, &schema, original_conflicts)?;
                Ok((value, parsed))
            })();
            match validated {
                Ok((value, parsed)) => {
                    if !events.is_empty() {
                        let boundary = store.append_attempt_transcript_events(
                            &transcript_step_id,
                            transcript_attempt,
                            &events,
                        )?;
                        send_transcript_boundary(control, &transcript_step_id, boundary);
                    }
                    record_conflict_resolution_output_artifact(
                        store,
                        metadata,
                        parent_step_id,
                        execution_sequence,
                        &value,
                    )?;
                    complete_conflict_resolution_execution(store, metadata, execution_sequence)?;
                    response.output = Some(HarnessOutput::Json(value));
                    return Ok(ConflictResolutionHarnessOutcome {
                        response,
                        resolution: parsed,
                        execution_sequence,
                    });
                }
                Err(error) if !repaired && !options.fix_only => {
                    repaired = true;
                    prompt = retry_prompt_for_invalid_output(
                        store,
                        &authoritative_prompt,
                        StepArtifactFormat::Json,
                        &error,
                        rejected_output_for_retry(&response),
                    )?;
                    record_conflict_resolution_prompt_artifact(
                        store,
                        metadata,
                        parent_step_id,
                        execution_sequence,
                        &prompt,
                    )?;
                }
                Err(error) => {
                    return Err(error.context(
                        "conflict-resolution output remained invalid after one structured repair",
                    ));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_git_commit_message(
        &self,
        step: &Step,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        mut prompt: String,
        control: &TaskControl,
        options: &GraphExecutionOptions,
        logs: &mut StepLogBuffer,
    ) -> Result<Option<CommitMessage>> {
        loop {
            let mut fresh = options.clone();
            fresh
                .refresh(store, metadata)
                .context(crate::harness_adapters::approval::ApprovalStop)?;
            let options = &fresh;
            let (profile, selection, _) =
                options.attempt_profile(step, store, metadata, process_cwd)?;
            let (harness, harness_options) = (profile.harness, profile.harness_options());
            let skill = resolved_step_skill(step, &options.run_options);

            let attempt = metadata
                .step(&step.id)
                .map(|step| step.attempts)
                .unwrap_or_default();
            ensure_step_attempt_transcript_artifact(store, metadata, &step.id, attempt)?;
            logs.flush_attempt_transcript(store, &step.id, attempt)?;
            let mut request = HarnessRequest {
                harness,
                harness_role: step.harness_role,
                step_id: step.id.clone(),
                skill: skill.clone(),
                skill_source: request_skill_source(metadata, step, harness, skill.as_deref()),
                prompt: prompt.clone(),
                image_attachments: Vec::new(),
                cwd: process_cwd.to_path_buf(),
                output_schema: step.output_schema.clone(),
                output_format: step.artifact_format,
                timeout: step.timeout(),
                mode: StepMode::ReadOnly,
                permission: PermissionPosture::ReadOnly,
                options: harness_options.clone(),
                execution: HarnessExecution::new(
                    HarnessExecutionControl::new(control.cancellation_token.clone(), attempt)
                        .with_question_auto_answer(options.run_options.question_auto_answer),
                    HarnessExecutionOutput::new(
                        None,
                        Some(store.stdout_path(&step.id)),
                        Some(store.stderr_path(&step.id)),
                        Some(store.step_transcript_path(&step.id)),
                    ),
                    HarnessExecutionWorkspace::new(
                        options.codex_process_owner.clone(),
                        Some(cwd.to_path_buf()),
                        options.project_environment.clone(),
                    )
                    .with_muse(crate::muse::Recovery::task(
                        harness,
                        store,
                        &step.id,
                        options.retry_step.as_deref() == Some(&step.id),
                    ))
                    .with_acp_recovery(crate::harness_adapters::AcpRecovery::for_harness(
                        harness,
                        store,
                        &step.id,
                        options.retry_step.as_deref(),
                    )?)
                    .with_catalog_root(&options.catalog_root)
                    .with_prompt_snapshot(metadata.prompt_snapshot.clone()),
                ),
            };
            request.execution.output.selection = Some(Box::new(selection.clone()));
            request.execution.output.images = metadata
                .step_execution(&step.id, attempt)
                .map(|e| {
                    crate::tui::image_history::ImageStore::execution(store, &step.id, e.sequence)
                })
                .transpose()?;
            let mut stream_capture =
                transcript_stream_capture_for_attempt(store, &step.id, attempt)?;
            let read_only_snapshot = Some(ReadOnlyWorktreeGuard::capture(cwd)?);
            let response = self
                .execute_audited_harness_request(
                    request,
                    store,
                    metadata,
                    &step.id,
                    &step.id,
                    attempt,
                    control,
                    &mut stream_capture,
                )
                .await;
            if let Some(disposition) = handle_harness_read_only_guard(
                &read_only_snapshot,
                step,
                store,
                metadata,
                control,
                attempt,
                &format!("read-only commit-message harness for step '{}'", step.id),
                &stream_capture,
            )? {
                return match disposition {
                    StepDisposition::Stopped => Ok(None),
                    _ => unreachable!("read-only mutation guard can only stop a task"),
                };
            }
            let response = match response {
                Ok(response) => response,
                Err(error) if is_provider_rate_limit_stop(&error) => return Ok(None),
                Err(error) => return Err(error).with_context(|| "generating git commit message"),
            };
            record_harness_final_prompt(store, &step.id, &response)?;
            append_unstreamed_response_transcript_segments(
                store,
                &step.id,
                attempt,
                &stream_capture,
                &response,
            )?;
            logs.flush_logs(store, &step.id)?;
            append_response_logs_if_missing(store, &step.id, &response)?;
            if let Some(question) = response.user_question {
                return Err(crate::structured_output::PendingHarnessQuestion {
                    question,
                    invocation: step.id.clone(),
                }
                .into());
            }
            match validate_response(step, &response, &WorkflowOutputSemanticContext::empty()) {
                Ok(output) => {
                    let message: CommitMessage = serde_json::from_value(output.as_json()?.clone())
                        .with_context(|| "reading git commit-message artifact")?;
                    return Ok(Some(message));
                }
                Err(error) if retry_available(metadata, step, RetryCounter::StructuredRepair)? => {
                    logs.flush_logs(store, &step.id)?;
                    record_retry_attempt(
                        store,
                        metadata,
                        &step.id,
                        RetryCounter::StructuredRepair,
                        None,
                    )?;
                    prompt = retry_prompt_for_invalid_output(
                        store,
                        &prompt,
                        step.artifact_format,
                        &error,
                        rejected_output_for_retry(&response),
                    )?;
                    store.write_prompt(&step.id, &prompt)?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_ask_user_step(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        question: &UserQuestion,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        repo: &GitRepo,
        run_worktree: &Utf8Path,
        process_cwd: &Utf8Path,
        control: &TaskControl,
        options: &GraphExecutionOptions,
    ) -> Result<StepDisposition> {
        if metadata
            .step(&step.id)
            .is_some_and(|m| m.status == StepStatus::Running)
        {
            mark_step_resumed_running(store, metadata, step, run_worktree, None)?;
        } else {
            mark_step_running(store, metadata, step, run_worktree, None)?;
        }
        send_step_started(control, store, metadata, step, run_worktree);
        if workflow_lifecycle_refresh_applies(step) {
            let preserve_refresh_edits = task_has_mutating_progress(store, metadata, graph)?;
            let apply_parent_patch_after_refresh =
                subtask_parent_patch_applies_after_refresh(metadata, preserve_refresh_edits);
            let attempt = metadata
                .step(&step.id)
                .map(|step| step.attempts)
                .unwrap_or(1);
            ensure_step_attempt_transcript_artifact(store, metadata, &step.id, attempt)?;
            let mut logs = StepLogBuffer::default();
            let outcome = self
                .run_workflow_lifecycle_worktree_refresh(
                    step,
                    graph,
                    store,
                    metadata,
                    repo,
                    run_worktree,
                    process_cwd,
                    control,
                    options,
                    preserve_refresh_edits,
                    apply_parent_patch_after_refresh,
                    &mut logs,
                )
                .await;
            logs.flush_attempt_transcript(store, &step.id, attempt)?;
            logs.flush_logs(store, &step.id)?;
            match outcome {
                Ok(LifecycleWorktreeRefreshOutcome::Ready) => {}
                Ok(LifecycleWorktreeRefreshOutcome::Waiting) => {
                    return Ok(StepDisposition::WaitingForUser);
                }
                Ok(LifecycleWorktreeRefreshOutcome::Blocked(message)) => {
                    record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                    return Ok(StepDisposition::BlockedImmediate(message));
                }
                Err(error) => {
                    let message = format!("{error:#}");
                    record_step_block_diagnostic(store, metadata, &step.id, &message)?;
                    if is_patch_capture_budget_error(&error) {
                        return Ok(StepDisposition::BlockedImmediate(message));
                    }
                    return Err(error);
                }
            }
        }
        queue_user_question(
            store,
            metadata,
            step,
            question.prompt.clone(),
            question.presentation.clone(),
        )
    }
}

fn verify_no_change(metadata: &TaskMetadata, path: &Utf8Path) -> Result<()> {
    let marker = metadata.no_change().context("missing no-change result")?;
    anyhow::ensure!(
        GitRepo::head_sha_at(path)? == marker.head
            && GitRepo::diff_binary_without_index_mutation(path)?.is_empty(),
        "Worktree changed since validation. Edits preserved. Retry Implement, restore the validated worktree and approve again, or Stop."
    );
    Ok(())
}

fn finish_no_change(metadata: &mut TaskMetadata, id: &str) -> Result<()> {
    metadata
        .step_mut(id)?
        .retry_state
        .no_change
        .as_mut()
        .context("missing no-change result")?
        .awaiting_approval = false;
    if id != "refactor" && metadata.step("refactor").is_some() {
        metadata.update_step("refactor", StepTaskMetadata::mark_skipped)?;
    }
    if metadata.in_plan_group() {
        metadata.update_step("git", StepTaskMetadata::mark_skipped)?;
        return Ok(());
    }
    for downstream in ["tests", "review", "git"] {
        metadata.update_step(downstream, StepTaskMetadata::mark_skipped)?;
    }
    Ok(())
}

pub(crate) const NO_CHANGE_QUESTION: &str = "No worktree changes. Finish without patch?";

pub(crate) type WorkspaceAutomation =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, StepAutomationMode>>;

struct CheckpointDecision<'a> {
    run_options: &'a TaskOptions,
    automation: StepAutomationMode,
}

impl TaskControl {
    fn steering_for(
        &self,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        step: &str,
        attempt: u32,
        invocation: u32,
    ) -> Option<crate::workflow_steering::Invocation> {
        if !self.tui_owned || step == "tests" {
            return None;
        }
        Some(crate::workflow_steering::Invocation::new(
            self.steering.clone()?,
            metadata.id,
            metadata.step_execution(step, attempt)?,
            invocation,
            store.root(),
        ))
    }

    fn decision<'a>(
        &self,
        workflow: &str,
        step: &Step,
        run_options: &'a TaskOptions,
    ) -> CheckpointDecision<'a> {
        use crate::workflows::types::TaskAutomationMode;
        let automation = match run_options.automation() {
            TaskAutomationMode::Manual => StepAutomationMode::Manual,
            TaskAutomationMode::Automatic => StepAutomationMode::Automatic,
            TaskAutomationMode::Default => self
                .live_automation
                .as_ref()
                .and_then(|rx| {
                    rx.borrow()
                        .get(workflow)?
                        .get(crate::artifacts::configuration_id(&step.id))
                        .copied()
                })
                .unwrap_or_else(|| run_options.resolved_step_automation(step)),
        };
        CheckpointDecision {
            run_options,
            automation,
        }
    }
}

fn handle_completed_step(
    step: &Step,
    graph: &WorkflowGraph,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    output: &HarnessOutput,
    decision: CheckpointDecision<'_>,
    automatic_review_reworks: &mut u32,
) -> Result<StepDisposition> {
    let CheckpointDecision {
        run_options,
        automation,
    } = decision;
    if let Some(StepCheckpointKind::ReviewResult) = step.checkpoint_kind() {
        let review = parse_review_artifact(step, output.as_json()?.clone())?;
        if review.is_blocking(run_options.review_minimum) {
            return match automation {
                StepAutomationMode::Automatic => {
                    let implement_step = review_rework_implement_step(graph, step)?;
                    if !automatic_review_rework_budget_available(
                        store,
                        &implement_step,
                        &step.id,
                        run_options.max_auto_reworks.count(),
                    )? {
                        return queue_checkpoint(
                            store,
                            metadata,
                            step,
                            "",
                            UserQuestionPresentation::ReviewApproval {
                                review_step: step.id.clone(),
                            },
                        );
                    }
                    let (feedback, indices) =
                        qualifying_feedback(&review, run_options.review_minimum, "")?;
                    store.record_review_rework(
                        &step.id,
                        &implement_step,
                        &feedback,
                        true,
                        output.as_json()?.clone(),
                        Some(indices.clone()),
                        Some(review_effort::snapshot(
                            &prospective_metadata(&store.storage_base()?, metadata)?,
                            graph,
                            &step.id,
                            &implement_step,
                            &review,
                            &indices,
                            None,
                        )?),
                    )?;
                    reset_rework_descendants(
                        store,
                        metadata,
                        graph,
                        &implement_step,
                        crate::artifacts::ReworkTrigger::Review,
                    )?;
                    *automatic_review_reworks += 1;
                    Ok(StepDisposition::ReworkFrom(implement_step))
                }
                StepAutomationMode::Manual => queue_checkpoint(
                    store,
                    metadata,
                    step,
                    "",
                    UserQuestionPresentation::ReviewApproval {
                        review_step: step.id.clone(),
                    },
                ),
            };
        }
    }

    match automation {
        StepAutomationMode::Automatic => Ok(StepDisposition::Continue),
        StepAutomationMode::Manual => {
            let question = if metadata.pending_no_change_approval(&step.id).is_some() {
                if plan_subtasks::removes_baseline(metadata, &step.id) {
                    "Remove the inherited implementation? Approve removal or send back to restore it and retry."
                } else {
                    NO_CHANGE_QUESTION
                }
            } else {
                ""
            };
            queue_checkpoint(
                store,
                metadata,
                step,
                question,
                checkpoint_presentation(step),
            )
        }
    }
}

// Resume an interrupted decision or finish an already recorded send-back.
fn recover_automatic_rework(
    control: &TaskControl,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
) -> Result<()> {
    if metadata.workflow_id != crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
        return Ok(());
    }
    let implement = metadata.active_implementation().to_owned();
    let Some(round) = metadata.latest_step_execution(&implement) else {
        return Ok(());
    };
    let current_source = |id: &str| {
        metadata
            .step(id)
            .filter(|step| step.status == StepStatus::Completed)
            .and_then(|_| metadata.latest_step_execution(id))
            .filter(|source| source.sequence > round.sequence)
            .map(|source| source.sequence)
    };
    let trigger = if let Some(review) = current_source("review")
        && store
            .review_reworks_with_sequence_for_step(&implement)?
            .iter()
            .any(|(seq, r)| *seq == Some(review) && r.automatic && r.implement_step == implement)
    {
        crate::artifacts::ReworkTrigger::Review
    } else if let Some(tests) = current_source("tests")
        && store
            .automatic_test_reworks_with_sequence()?
            .iter()
            .any(|(seq, r)| *seq == Some(tests) && r.implement_step == implement)
    {
        crate::task_tests::test_rework_trigger(metadata, &implement)
    } else {
        // No request was appended. Only replay an undecided result, never an
        // accepted failed Tests checkpoint or an explicitly overridden Review.
        let Some(id) = ["review", "tests"].into_iter().find(|id| {
            current_source(id).is_some()
                && metadata
                    .step(id)
                    .is_some_and(|s| s.retry_state.pending_rework)
        }) else {
            return Ok(());
        };
        let step = graph.step(id).context("missing rework source step")?;
        let options = restore_task_options(metadata);
        let decision = control.decision(&metadata.workflow_id, step, &options);
        if id == "tests" {
            let automatic = decision.automation == StepAutomationMode::Automatic;
            handle_failed_tests_step(step, graph, store, metadata, automatic)?;
        } else {
            let output = HarnessOutput::Json(store.read_artifact(id)?);
            handle_completed_step(step, graph, store, metadata, &output, decision, &mut 0)?;
        }
        return Ok(());
    };
    reset_rework_descendants(store, metadata, graph, &implement, trigger)
}

fn automatic_review_rework_budget_available(
    store: &ArtifactStore,
    implement_step: &str,
    review_step: &str,
    limit: usize,
) -> Result<bool> {
    Ok(store
        .review_reworks_for_step(implement_step)?
        .into_iter()
        .filter(|rework| rework.automatic && rework.review_step == review_step)
        .count()
        < limit)
}

fn handle_blocked_step_disposition(
    step: &Step,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    automation: StepAutomationMode,
    message: String,
) -> Result<StepDisposition> {
    if conflict_scope::active(metadata, &step.id) {
        return Ok(StepDisposition::BlockedImmediate(message));
    }
    if matches!(step.kind, StepKind::AskUser { .. }) {
        return Ok(StepDisposition::Blocked(message));
    }
    if step.harness_role == Some(HarnessRole::Refactor) {
        refactor::freeze_failure(store, metadata)?;
        return queue_failure_checkpoint(store, metadata, step, &message);
    }
    if step_has_successful_artifact(store, metadata, step) {
        return handle_artifact_backed_failed_step(step, store, metadata, automation, message);
    }
    handle_failed_executable_step(step, store, metadata, automation, message)
}

fn handle_artifact_backed_failed_step(
    step: &Step,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    automation: StepAutomationMode,
    message: String,
) -> Result<StepDisposition> {
    match automation {
        StepAutomationMode::Manual => queue_artifact_failure_checkpoint(store, metadata, step),
        StepAutomationMode::Automatic => {
            let prior_automatic_retries = store
                .failure_retries_for_step(&step.id)?
                .into_iter()
                .filter(|retry| retry.automatic)
                .count();
            if prior_automatic_retries == 0 {
                store.append_failure_retry(&step.id, "", &message, true)?;
                if metadata.workflow_id == "plan_implement_review"
                    && step.id == metadata.active_implementation()
                {
                    metadata.step_mut(&step.id)?.retry_state.next_retry =
                        Some(crate::artifacts::RetryCause::Automatic);
                }
                metadata.update_step(&step.id, |step_meta| {
                    step_meta.reset_for_retry();
                })?;
                store.remove_question(&step.id)?;
                store.write_runtime_metadata_preserving_user_fields(metadata)?;
                Ok(StepDisposition::ReworkFrom(step.id.clone()))
            } else {
                queue_artifact_failure_checkpoint(store, metadata, step)
            }
        }
    }
}

fn handle_failed_executable_step(
    step: &Step,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    automation: StepAutomationMode,
    message: String,
) -> Result<StepDisposition> {
    if conflict_scope::active(metadata, &step.id) {
        return Ok(StepDisposition::BlockedImmediate(message));
    }
    if step.harness_role == Some(HarnessRole::Refactor) {
        if let Err(error) = refactor::freeze_failure(store, metadata) {
            return Ok(StepDisposition::BlockedImmediate(format!(
                "{message}. Refactor recovery capture failed: {error:#}"
            )));
        }
        return queue_failure_checkpoint(store, metadata, step, &message);
    }
    if matches!(step.kind, StepKind::AskUser { .. })
        || step_has_successful_artifact(store, metadata, step)
    {
        return Ok(StepDisposition::Blocked(message));
    }

    match automation {
        StepAutomationMode::Manual => queue_failure_checkpoint(store, metadata, step, &message),
        StepAutomationMode::Automatic => {
            let prior_automatic_retries = store
                .failure_retries_for_step(&step.id)?
                .into_iter()
                .filter(|retry| retry.automatic)
                .count();
            if prior_automatic_retries == 0 {
                if matches!(
                    step.kind,
                    StepKind::Tool {
                        tool: ToolSpec::Git { .. }
                    }
                ) && let Err(error) = remember_git_retry_patch(store, metadata, &step.id)
                {
                    return queue_failure_checkpoint(
                        store,
                        metadata,
                        step,
                        &format!("{message}\n{error:#}"),
                    );
                }
                store.append_failure_retry(&step.id, "", &message, true)?;
                if metadata.workflow_id == "plan_implement_review"
                    && step.id == metadata.active_implementation()
                {
                    metadata.step_mut(&step.id)?.retry_state.next_retry =
                        Some(crate::artifacts::RetryCause::Automatic);
                }
                metadata.update_step(&step.id, |step_meta| {
                    step_meta.reset_for_retry();
                })?;
                store.remove_question(&step.id)?;
                store.write_runtime_metadata_preserving_user_fields(metadata)?;
                Ok(StepDisposition::ReworkFrom(step.id.clone()))
            } else {
                queue_failure_checkpoint(store, metadata, step, &message)
            }
        }
    }
}

fn step_has_successful_artifact(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step: &Step,
) -> bool {
    metadata
        .step(&step.id)
        .and_then(|step_meta| step_meta.artifact.as_deref())
        .map(|artifact| store.root().join(artifact).exists())
        .unwrap_or_else(|| {
            store
                .latest_execution(&step.id)
                .is_ok_and(|execution| execution.output_path(step.artifact_format).exists())
        })
}

fn checkpoint_presentation(step: &Step) -> UserQuestionPresentation {
    match step.checkpoint_kind() {
        Some(StepCheckpointKind::WorkflowPlan) => UserQuestionPresentation::PlanApproval {
            plan_step: step.id.clone(),
        },
        Some(StepCheckpointKind::ReviewResult) => UserQuestionPresentation::ReviewApproval {
            review_step: step.id.clone(),
        },
        None => UserQuestionPresentation::Checkpoint {
            step: step.id.clone(),
        },
    }
}

fn queue_checkpoint(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    question: &str,
    presentation: UserQuestionPresentation,
) -> Result<StepDisposition> {
    queue_user_question(store, metadata, step, question.to_owned(), presentation)
}

pub(crate) const GIT_FAILURE_ACTION: &str = "Git failed. Retry reloads model settings, or choose Stop. For an unavailable model, edit the originating workflow diagram or the target role settings. Clear the diagram override to inherit the target role.";

pub(crate) fn git_failure_question(root: &Utf8Path, meta: &TaskMetadata, id: &str) -> String {
    use crate::artifacts::SelectionOrigin;
    let Some(exec) = meta.latest_step_execution(id) else {
        return GIT_FAILURE_ACTION.into();
    };
    let last = exec.requests.last();
    let audits = read_json::<Vec<HarnessInvocationAudit>>(
        root.join(&exec.execution_dir)
            .join("harness-invocations.json"),
    )
    .unwrap_or_default();
    let audit = audits.last().filter(|a| {
        a.attempt == exec.attempt
            && last.is_none_or(|r| r.index == a.invocation_index && r.owner == exec.sequence)
    });
    let request = audit.and_then(|a| a.selection.as_deref()).or(last);
    if audit
        .map(|a| a.status)
        .or_else(|| request.map(|r| r.status))
        != Some(HarnessInvocationStatus::Failed)
    {
        return GIT_FAILURE_ACTION.into();
    }
    let selection = request.map(|r| &r.selection);
    let (name, harness, model, effort) = if let Some(a) = audit {
        (
            &a.step_id,
            a.harness,
            a.requested_model.as_deref(),
            a.requested_effort.as_deref(),
        )
    } else if let Some(s) = selection {
        (&s.step, s.harness, s.model.as_deref(), s.effort.as_deref())
    } else {
        return GIT_FAILURE_ACTION.into();
    };
    let source = match selection.map(|s| s.model_origin) {
        Some(SelectionOrigin::Diagram) => "workflow diagram",
        Some(SelectionOrigin::TaskApproval) => "task approval",
        Some(SelectionOrigin::Rework) => "Review repair",
        Some(SelectionOrigin::RoleOverride) => "role override",
        Some(SelectionOrigin::Profile) => "target role or preset",
        Some(SelectionOrigin::Catalog) => "catalog default",
        Some(SelectionOrigin::Provider) => "provider default",
        Some(SelectionOrigin::StepOverride) => "saved step override",
        None => "unknown",
    };
    format!(
        "{GIT_FAILURE_ACTION}\nFailed request {name} ({}) / {} / {}. Model source {source}.",
        harness.real_kind().display_name(),
        model.unwrap_or("Default"),
        effort.unwrap_or("Default")
    )
}

fn queue_failure_checkpoint(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    error: &str,
) -> Result<StepDisposition> {
    let question = if matches!(
        step.kind,
        StepKind::Tool {
            tool: ToolSpec::Git { .. }
        }
    ) {
        git_failure_question(store.root(), metadata, &step.id)
    } else if step_is_workflow_plan_checkpoint(step) {
        format!("Step '{}' failed. Retry it or stop the workflow.", step.id)
    } else if step.id == "replan" {
        "Replan failed. Retry, Use original plan, or Stop.".to_owned()
    } else if step.harness_role == Some(HarnessRole::Refactor) {
        "Refactor failed. Continue restores the accepted implementation. Retry or Stop to keep the current edits.".to_owned()
    } else {
        format!(
            "Step '{}' failed. Continue to skip this step, retry it, or stop the workflow.",
            step.id
        )
    };
    let queued = QueuedUserQuestion {
        explain: None,
        task_id: metadata.id,
        step_id: step.id.clone(),
        question,
        presentation: UserQuestionPresentation::Failure {
            step: step.id.clone(),
        },
        question_kind: None,
        resolver_invocation: None,
        options: Vec::new(),
        remaining: Default::default(),
        output_schema: step.output_schema.clone(),
        restored_indices: Vec::new(),
    };
    store.publish_question_with_error(metadata, &step.id, &queued, Some(error))?;
    Ok(StepDisposition::WaitingForUser)
}

fn queue_artifact_failure_checkpoint(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
) -> Result<StepDisposition> {
    queue_checkpoint(
        store,
        metadata,
        step,
        "Step produced a blocking artifact. Continue to accept it, retry this step, or stop the workflow.",
        checkpoint_presentation(step),
    )
}

fn ensure_question_identity(q: &mut crate::harness_adapters::HarnessUserQuestion) {
    if q.explain.is_some() {
        return;
    }
    if matches!(
        q.kind,
        HarnessQuestionKind::Clarification | HarnessQuestionKind::CodexAppServerUserInput
    ) {
        q.explain = Some(crate::user_questions::ExplainIdentity::new(false));
    } else if q.kind.is_acp_question() || q.kind == HarnessQuestionKind::AcpForm {
        let mut id = crate::user_questions::ExplainIdentity::new(false);
        id.secret = true;
        q.explain = Some(id);
    }
}

fn append_question_event(
    store: &ArtifactStore,
    control: Option<&TaskControl>,
    step: &str,
    attempt: u32,
    event: TranscriptEvent,
) -> Result<()> {
    if attempt > 0 {
        let boundary = store.append_attempt_transcript_events(step, attempt, [&event])?;
        if let Some(control) = control
            && !send_transcript_boundary(control, step, boundary)
        {
            forward_harness_event(
                control,
                HarnessStreamEvent::SemanticTranscript {
                    step_id: step.to_owned(),
                    event,
                },
            );
        }
    }
    Ok(())
}

fn queue_auto_answer_selection(
    question: &crate::harness_adapters::HarnessUserQuestion,
) -> Option<crate::user_questions::AutoAnswerSelection> {
    if question.kind.is_muse() {
        return None;
    }
    let sensitive = question.explain.as_ref().is_some_and(|e| e.secret);
    crate::user_questions::resolve_recommended_auto_answer(question, sensitive, None)
}

#[allow(clippy::too_many_arguments)]
fn record_auto_answered_question(
    store: &ArtifactStore,
    step_id: &str,
    resolver: bool,
    control: Option<&TaskControl>,
    transcript_step: &str,
    attempt: u32,
    question: &crate::harness_adapters::HarnessUserQuestion,
    answer: &HarnessLiveAnswer,
) -> Result<()> {
    let mut question = question.clone();
    ensure_question_identity(&mut question);
    let (event, _) = crate::user_questions::auto_answer_exchange(&question, answer);
    append_question_event(store, control, transcript_step, attempt, event)?;
    let kind = answer_kind_for_harness_question(question.kind);
    let kind = if resolver && kind == StepUserAnswerKind::Clarification {
        StepUserAnswerKind::ResolverClarification
    } else {
        kind
    };
    let value = if question.kind.is_muse() {
        Value::String("Muse decision recorded".into())
    } else {
        answer.answer.clone()
    };
    store.append_step_user_answer_with_kind(step_id, &question.question, value, kind)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn drain_auto_answered_batch(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step_id: &str,
    resolver_invocation: Option<&str>,
    attempt: u32,
    control: Option<&TaskControl>,
    transcript_step: &str,
    batch: HarnessQuestionBatch,
) -> Result<Option<HarnessQuestionBatch>> {
    let auto = metadata
        .runtime_options
        .as_ref()
        .is_some_and(|options| options.question_auto_answer.auto_answers_recommended());
    if !auto {
        return Ok(Some(batch));
    }
    let mut questions = std::iter::once(batch.first)
        .chain(batch.remaining)
        .collect::<std::collections::VecDeque<_>>();
    while let Some(front) = questions.front() {
        let Some(selection) = queue_auto_answer_selection(front) else {
            break;
        };
        let question = questions.pop_front().expect("front question");
        let answer = selection.to_live_answer(None);
        record_auto_answered_question(
            store,
            step_id,
            resolver_invocation.is_some(),
            control,
            transcript_step,
            attempt,
            &question,
            &answer,
        )?;
    }
    let first = questions.pop_front();
    Ok(first.map(|first| HarnessQuestionBatch {
        first,
        remaining: questions,
    }))
}

fn queue_harness_user_question(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    batch: HarnessQuestionBatch,
    invocation: &str,
    live: bool,
) -> Result<StepDisposition> {
    let mut batch = batch;
    for q in std::iter::once(&mut batch.first).chain(&mut batch.remaining) {
        ensure_question_identity(q);
    }
    if !live {
        let attempt = metadata
            .step(&step.id)
            .map(|step| step.attempts)
            .unwrap_or_default();
        let Some(drained) = drain_auto_answered_batch(
            store,
            metadata,
            &step.id,
            (invocation != step.id).then_some(invocation),
            attempt,
            None,
            &step.id,
            batch,
        )?
        else {
            store.remove_question(&step.id)?;
            metadata.update_step(&step.id, |step_meta| {
                step_meta.status = StepStatus::Running;
                step_meta.error = None;
                step_meta.pending_question = None;
            })?;
            return Ok(StepDisposition::ReworkFrom(step.id.clone()));
        };
        batch = drained;
    }
    let queued = QueuedUserQuestion {
        explain: batch.first.explain,
        task_id: metadata.id,
        step_id: step.id.clone(),
        question: batch.first.question,
        presentation: UserQuestionPresentation::Question,
        question_kind: Some(batch.first.kind),
        resolver_invocation: (invocation != step.id).then(|| invocation.to_owned()),
        options: batch.first.options,
        remaining: batch.remaining,
        output_schema: step.output_schema.clone(),
        restored_indices: batch.first.restored_indices,
    };
    if !live && let Some(id) = queued.explain.as_deref() {
        let attempt = metadata.step(&step.id).map_or(0, |s| s.attempts);
        if id.fields.is_empty() {
            append_question_event(
                store,
                None,
                &step.id,
                attempt,
                crate::user_questions::exchange(id, &queued.question, None, false),
            )?;
        } else {
            for event in id.form_events(None) {
                append_question_event(store, None, &step.id, attempt, event)?;
            }
        }
    }
    persist_user_question(store, metadata, step, queued)
}

fn queue_user_question(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    question: String,
    presentation: UserQuestionPresentation,
) -> Result<StepDisposition> {
    let queued = QueuedUserQuestion {
        explain: None,
        task_id: metadata.id,
        step_id: step.id.clone(),
        question,
        presentation,
        question_kind: None,
        resolver_invocation: None,
        options: Vec::new(),
        remaining: Default::default(),
        output_schema: step.output_schema.clone(),
        restored_indices: Vec::new(),
    };
    persist_user_question(store, metadata, step, queued)
}

fn persist_user_question(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    queued: QueuedUserQuestion,
) -> Result<StepDisposition> {
    store.publish_waiting_question(metadata, &step.id, &queued)?;
    Ok(StepDisposition::WaitingForUser)
}

struct PendingLiveHarnessQuestion {
    step: Step,
    resolver_invocation: Option<String>,
    batch: HarnessQuestionBatch,
}

impl PendingLiveHarnessQuestion {
    fn close(
        &self,
        store: &ArtifactStore,
        control: &TaskControl,
        step: &str,
        attempt: u32,
    ) -> Result<()> {
        let question = &self.batch.first;
        if let Some(id) = question.explain.as_deref() {
            append_question_event(
                store,
                Some(control),
                step,
                attempt,
                crate::user_questions::exchange(id, &question.question, None, true),
            )?;
        }
        Ok(())
    }

    fn matches_answer(&self, answer: &HarnessLiveAnswer) -> bool {
        let question = &self.batch.first;
        !question.kind.correlated()
            || crate::acp::question_request_token(&question.question)
                .is_some_and(|id| answer.answer["acpRequest"] == id)
    }

    fn persist(
        &self,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
    ) -> Result<HarnessStreamEvent> {
        queue_harness_user_question(
            store,
            metadata,
            &self.step,
            self.batch.clone(),
            self.resolver_invocation.as_deref().unwrap_or(&self.step.id),
            true,
        )?;
        Ok(HarnessStreamEvent::UserQuestion {
            step_id: self.step.id.clone(),
            batch: self.batch.first.clone().into(),
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn start_live_harness_question(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    control: &TaskControl,
    resolver_invocation: Option<&str>,
    transcript_step: &str,
    attempt: u32,
    batch: HarnessQuestionBatch,
    capture: &mut TranscriptStreamCapture,
    formatter: &mut CodexJsonlDisplayFormatter,
    batcher: &mut HarnessStreamBatcher,
) -> Result<PendingLiveHarnessQuestion> {
    if control.live_answer_receiver.is_none() {
        bail!("harness requested live user input, but this task has no live answer channel");
    }
    let mut batch = batch;
    for q in std::iter::once(&mut batch.first).chain(&mut batch.remaining) {
        ensure_question_identity(q);
    }
    let pending = PendingLiveHarnessQuestion {
        step: step.clone(),
        resolver_invocation: resolver_invocation.map(str::to_owned),
        batch,
    };
    let event = pending.persist(store, metadata)?;
    record_and_forward_harness_event(
        store,
        control,
        transcript_step,
        attempt,
        event,
        capture,
        formatter,
        batcher,
    )?;
    if let Some(id) = pending.batch.first.explain.as_deref() {
        capture.mark_semantic_seen();
        append_question_event(
            store,
            Some(control),
            transcript_step,
            attempt,
            crate::user_questions::exchange(id, &pending.batch.first.question, None, false),
        )?;
    }
    Ok(pending)
}

#[allow(clippy::too_many_arguments)]
fn complete_live_harness_question(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    control: &TaskControl,
    mut pending: PendingLiveHarnessQuestion,
    transcript_step: &str,
    attempt: u32,
    answer: HarnessLiveAnswer,
    capture: &mut TranscriptStreamCapture,
    sender: &std::sync::mpsc::Sender<HarnessLiveAnswer>,
) -> Result<Option<PendingLiveHarnessQuestion>> {
    let step = &pending.step;
    let question = &pending.batch.first;
    if let Some(id) = question.explain.as_deref() {
        let indices = if answer.selected_indices.is_empty() {
            std::slice::from_ref(&answer.selected_index)
        } else {
            &answer.selected_indices
        };
        let fallback = harness_answer_text(HarnessAnswerQuoteSource {
            answer: &answer.answer,
            notes: answer.notes.as_deref(),
            selected_index: None,
            options: &question.options,
        });
        let text = crate::user_questions::display_answer(
            question.kind,
            &question.options,
            indices,
            answer.notes.as_deref(),
            &fallback,
        );
        append_question_event(
            store,
            Some(control),
            transcript_step,
            attempt,
            id.submission(
                &question.question,
                &text,
                answer.selected_index,
                &answer.selected_indices,
                answer.notes.as_deref(),
            ),
        )?;
    } else if !question.kind.is_muse() {
        append_live_harness_answer_transcript(
            store,
            control,
            transcript_step,
            attempt,
            capture,
            &answer,
            &question.options,
        )?;
    }
    let kind = answer_kind_for_harness_question(question.kind);
    let kind = if pending.resolver_invocation.is_some() && kind == StepUserAnswerKind::Clarification
    {
        StepUserAnswerKind::ResolverClarification
    } else {
        kind
    };
    store.append_step_user_answer_with_kind(
        &step.id,
        &question.question,
        if question.kind.is_muse() {
            Value::String("Muse decision recorded".into())
        } else {
            answer.answer.clone()
        },
        kind,
    )?;
    let next = if let Some(first) = pending.batch.remaining.pop_front() {
        // Advance the durable pointer before exposing the next dialog or
        // acknowledging the answer to the adapter. Stay waiting throughout.
        if let Some(id) = first.explain.as_deref() {
            append_question_event(
                store,
                Some(control),
                transcript_step,
                attempt,
                crate::user_questions::exchange(id, &first.question, None, false),
            )?;
        }
        pending.batch.first = first;
        forward_harness_event(control, pending.persist(store, metadata)?);
        Some(pending)
    } else {
        store.remove_question(&step.id)?;
        metadata.update_step(&step.id, |step_meta| {
            step_meta.status = StepStatus::Running;
            step_meta.error = None;
            step_meta.pending_question = None;
        })?;
        store.set_task_status(metadata, TaskStatus::Running)?;
        None
    };
    sender
        .send(answer)
        .map_err(|_| anyhow!("live harness answer receiver closed"))?;
    Ok(next)
}

struct HarnessAnswerQuoteSource<'a> {
    answer: &'a Value,
    notes: Option<&'a str>,
    selected_index: Option<usize>,
    options: &'a [UserQuestionOption],
}

fn queued_answer_event(
    id: &crate::user_questions::ExplainIdentity,
    queued: &QueuedUserQuestion,
    answer: &Value,
) -> TranscriptEvent {
    let indices = answer["indices"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(&answer["index"]))
        .iter()
        .filter_map(Value::as_u64)
        .map(|i| (i as usize).saturating_sub(1))
        .collect::<Vec<_>>();
    let text = queued_answer_text(queued, answer, &indices);
    let (selected, checked) = if answer["indices"].is_array() {
        (usize::MAX, indices.as_slice())
    } else {
        (indices.first().copied().unwrap_or(usize::MAX), &[][..])
    };
    id.submission(
        &queued.question,
        &text,
        selected,
        checked,
        answer["notes"].as_str(),
    )
}

fn queued_answer_text(queued: &QueuedUserQuestion, answer: &Value, indices: &[usize]) -> String {
    if indices.is_empty() {
        // CLI callers may submit literal text without a dialog selection.
        if let Some(text) = answer.as_str().or_else(|| answer["answer"].as_str()) {
            return match answer["notes"]
                .as_str()
                .filter(|n| !n.is_empty() && *n != text)
            {
                Some(notes) => format!("{text}\n{notes}"),
                None => text.to_owned(),
            };
        }
        return harness_answer_text(HarnessAnswerQuoteSource {
            answer,
            notes: None,
            selected_index: None,
            options: &queued.options,
        });
    }
    crate::user_questions::display_answer(
        queued
            .question_kind
            .unwrap_or(HarnessQuestionKind::Clarification),
        &queued.options,
        indices,
        answer["notes"].as_str(),
        answer["answer"].as_str().unwrap_or_default(),
    )
}

fn append_queued_harness_answer_transcript(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    answer: &Value,
    options: &[UserQuestionOption],
) -> Result<()> {
    let quote = format_harness_answer_quote(HarnessAnswerQuoteSource {
        answer,
        notes: None,
        selected_index: None,
        options,
    });
    append_harness_answer_quote_transcript(store, None, step_id, attempt, None, &quote)
}

fn append_live_harness_answer_transcript(
    store: &ArtifactStore,
    control: &TaskControl,
    step_id: &str,
    attempt: u32,
    stream_capture: &TranscriptStreamCapture,
    answer: &HarnessLiveAnswer,
    options: &[UserQuestionOption],
) -> Result<()> {
    let quote = format_harness_answer_quote(HarnessAnswerQuoteSource {
        answer: &answer.answer,
        notes: answer.notes.as_deref(),
        selected_index: Some(answer.selected_index),
        options,
    });
    append_harness_answer_quote_transcript(
        store,
        Some(control),
        step_id,
        attempt,
        Some(stream_capture),
        &quote,
    )
}

fn format_harness_answer_quote(source: HarnessAnswerQuoteSource<'_>) -> String {
    let text = harness_answer_text(source);
    markdown_quote(&text)
}

fn harness_answer_text(source: HarnessAnswerQuoteSource<'_>) -> String {
    let notes = source
        .notes
        .map(str::trim)
        .filter(|notes| !notes.is_empty())
        .or_else(|| {
            source
                .answer
                .get("notes")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|notes| !notes.is_empty())
        });
    let mut selected = Vec::new();
    if let Some(answers) = source.answer.get("answers").and_then(Value::as_array) {
        selected.extend(
            answers
                .iter()
                .filter_map(|answer| match answer {
                    Value::String(label) => Some(label.trim()),
                    Value::Object(answer) => {
                        answer.get("answer").and_then(Value::as_str).map(str::trim)
                    }
                    _ => None,
                })
                .filter(|label| !label.is_empty()),
        );
    } else if let Some(indices) = source.answer.get("indices").and_then(Value::as_array) {
        selected.extend(
            indices
                .iter()
                .filter_map(Value::as_u64)
                .filter_map(|index| {
                    let option_index = if index == 0 {
                        0
                    } else {
                        usize::try_from(index).ok()? - 1
                    };
                    source.options.get(option_index)
                })
                .map(|option| option.label.trim())
                .filter(|label| !label.is_empty()),
        );
    }
    if !selected.is_empty() {
        let selected = selected.join(", ");
        return match notes {
            Some(notes) => format!("{selected}\n{notes}"),
            None => selected,
        };
    }
    if let Some(notes) = notes {
        return notes.to_owned();
    }
    if let Some(answer) = source
        .answer
        .get("answer")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|answer| !answer.is_empty())
    {
        return answer.to_owned();
    }
    if let Some(answer) = source
        .answer
        .as_str()
        .map(str::trim)
        .filter(|answer| !answer.is_empty())
    {
        return answer.to_owned();
    }
    if let Some(index) = source
        .answer
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
    {
        let option_index = if index == 0 { 0 } else { index - 1 };
        if let Some(option) = source.options.get(option_index) {
            return option.label.clone();
        }
    }
    if let Some(index) = source.selected_index
        && let Some(option) = source.options.get(index)
    {
        return option.label.clone();
    }
    serde_json::to_string_pretty(source.answer).unwrap_or_else(|_| source.answer.to_string())
}

fn markdown_quote(text: &str) -> String {
    if text.is_empty() {
        return ">\n".to_owned();
    }
    let mut quote = String::new();
    for line in text.lines() {
        if line.is_empty() {
            quote.push_str(">\n");
        } else {
            let _ = writeln!(quote, "> {line}");
        }
    }
    quote
}

fn append_harness_answer_quote_transcript(
    store: &ArtifactStore,
    control: Option<&TaskControl>,
    step_id: &str,
    attempt: u32,
    stream_capture: Option<&TranscriptStreamCapture>,
    quote: &str,
) -> Result<()> {
    if attempt == 0 || quote.is_empty() {
        return Ok(());
    }
    if attempt_transcript_has_semantic(store, step_id, attempt, stream_capture)? {
        let event = harness_answer_transcript_event(quote.to_owned());
        let boundary = store.append_attempt_transcript_events(step_id, attempt, [&event])?;
        if let Some(control) = control
            && !send_transcript_boundary(control, step_id, boundary)
        {
            forward_harness_event(
                control,
                HarnessStreamEvent::SemanticTranscript {
                    step_id: step_id.to_owned(),
                    event,
                },
            );
        }
    } else {
        store.append_attempt_transcript_segment(
            step_id,
            attempt,
            TranscriptStreamKind::Stdout,
            quote,
        )?;
    }
    Ok(())
}

fn attempt_transcript_has_semantic(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    stream_capture: Option<&TranscriptStreamCapture>,
) -> Result<bool> {
    if let Some(stream_capture) = stream_capture {
        return Ok(stream_capture.has_semantic());
    }
    let path = store.attempt_transcript_artifact_path(step_id, attempt);
    if !path.exists() {
        return Ok(false);
    }
    let source =
        fs::read_to_string(&path).with_context(|| format!("reading attempt transcript {path}"))?;
    Ok(transcript_source_has_semantic_markers(&source))
}

fn harness_answer_transcript_event(quote: String) -> TranscriptEvent {
    TranscriptEvent::tool_output(
        Some(TRANSCRIPT_HARNESS_ANSWER_METHOD.to_owned()),
        Some(TRANSCRIPT_HARNESS_ANSWER_NAME.to_owned()),
        quote,
    )
}

async fn receive_live_harness_answer(
    control: &TaskControl,
    _pending: Option<&PendingLiveHarnessQuestion>,
) -> Result<Option<HarnessLiveAnswer>> {
    let Some(receiver) = &control.live_answer_receiver else {
        bail!("harness requested live user input, but this task has no live answer channel");
    };
    let mut receiver = receiver.lock().await;
    receiver
        .recv()
        .await
        .map(Some)
        .ok_or_else(|| anyhow!("live harness answer channel closed"))
}

fn answer_kind_for_harness_question(kind: HarnessQuestionKind) -> StepUserAnswerKind {
    match kind {
        HarnessQuestionKind::Clarification
        | HarnessQuestionKind::AcpForm
        | HarnessQuestionKind::AcpFormQuestion { .. }
        | HarnessQuestionKind::AcpQuestion { .. }
        | HarnessQuestionKind::AcpOpenCodeQuestion { .. }
        | HarnessQuestionKind::CodexAppServerUserInput => StepUserAnswerKind::Clarification,
        HarnessQuestionKind::CodexUpdate
        | HarnessQuestionKind::CodexAppServerApproval
        | HarnessQuestionKind::MusePermission
        | HarnessQuestionKind::MuseInput { .. }
        | HarnessQuestionKind::AcpPermission => StepUserAnswerKind::TerminalControl,
    }
}

pub(crate) fn parse_review_artifact(step: &Step, value: Value) -> Result<ReviewResultV3> {
    match step.output_type_title() {
        Some("ReviewResultV3") => {
            let review: ReviewResultV3 =
                serde_json::from_value(value).context("reading rated review blockers")?;
            validate_review_issues(review.blockers.iter().map(|b| b.issue.as_str()))?;
            Ok(review)
        }
        _ => bail!("step '{}' has no saved review schema", step.id),
    }
}

fn qualifying_feedback(
    review: &ReviewResultV3,
    minimum: ReviewMinimum,
    note: &str,
) -> Result<(String, Vec<usize>)> {
    let (indices, mut lines): (Vec<_>, Vec<_>) = review
        .checklist()
        .into_iter()
        .filter(|row| row.impact.qualifies(minimum))
        .map(|row| (row.index, row.feedback()))
        .unzip();
    if !note.trim().is_empty() {
        lines.push(note.trim().to_owned());
    }
    if lines.is_empty() {
        bail!("No findings meet the minimum impact. Enter feedback to request rework.");
    }
    Ok((lines.join("\n"), indices))
}

fn review_rework_feedback(review: &ReviewResultV3) -> String {
    review_feedback_lines(review).join("\n")
}

fn review_feedback_lines(review: &ReviewResultV3) -> Vec<String> {
    review
        .checklist()
        .into_iter()
        .map(|row| row.feedback())
        .collect()
}

fn compact_review_feedback(review: &ReviewResultV3, feedback: &str) -> String {
    let mut blockers = review_feedback_lines(review);
    let mut seen = std::collections::HashSet::new();
    blockers.retain(|blocker| !blocker.is_empty() && seen.insert(blocker.clone()));
    let mut rendered = blockers.join("\n\n");
    // Automatic rework and an empty checkpoint answer both record the generated review feedback.
    if feedback.trim() != review_rework_feedback(review).trim() {
        let issues = review.blocker_texts();
        let quoted_blockers: Vec<Vec<_>> = blockers
            .iter()
            .map(String::as_str)
            .chain(issues)
            .map(|blocker| blocker.trim().lines().map(str::trim).collect())
            .filter(|lines: &Vec<_>| !lines.is_empty())
            .collect();
        let lines: Vec<_> = feedback.lines().collect();
        let mut remaining = lines.as_slice();
        let mut note = Vec::new();
        while let Some((line, tail)) = remaining.split_first() {
            let matched = quoted_blockers
                .iter()
                .filter(|blocker| {
                    remaining.len() >= blocker.len()
                        && remaining.iter().zip(blocker.iter()).all(|(line, issue)| {
                            let line = line.trim();
                            line == *issue
                                || line
                                    .strip_prefix('>')
                                    .is_some_and(|quote| quote.trim() == *issue)
                        })
                })
                .map(Vec::len)
                .max();
            if let Some(len) = matched {
                remaining = &remaining[len..];
            } else {
                note.push(*line);
                remaining = tail;
            }
        }
        let note = note.join("\n");
        if !note.trim().is_empty() {
            if !rendered.is_empty() {
                rendered.push('\n');
            }
            rendered.push_str(note.trim_end());
        }
    }
    rendered
}

fn review_rework_implement_step(graph: &WorkflowGraph, review_step: &Step) -> Result<String> {
    review_step
        .required_artifacts
        .iter()
        .filter_map(|required| graph.step(required))
        .find(|step| step.mode == StepMode::Mutating)
        .map(|step| step.id.clone())
        .ok_or_else(|| {
            anyhow!(
                "review approval step '{}' does not depend on a mutating implementation step",
                review_step.id
            )
        })
}

fn handle_failed_tests_step(
    step: &Step,
    graph: &WorkflowGraph,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    automatic: bool,
) -> Result<StepDisposition> {
    if automatic {
        match prepare_task_test_rework(
            store,
            metadata,
            graph,
            TaskTestReworkRequest::AutomaticFailure {
                tests_step: &step.id,
            },
        )? {
            TaskTestReworkOutcome::Applied(rework) => {
                return Ok(StepDisposition::ReworkFrom(rework.implement_step));
            }
            TaskTestReworkOutcome::AutomaticBudgetExhausted(_) => {
                let prompt = failed_tests_checkpoint_prompt(
                    store,
                    metadata,
                    graph,
                    &step.id,
                    "Workflow tests failed. Continue to accept the failed tests artifact, retry/rework, or stop the task.",
                    Some(AUTOMATIC_TEST_REWORK_PAUSED_NOTICE),
                );
                reset_descendant_steps_after_checkpoint(store, metadata, graph, &step.id)?;
                return queue_checkpoint(
                    store,
                    metadata,
                    step,
                    &prompt,
                    checkpoint_presentation(step),
                );
            }
            TaskTestReworkOutcome::NotApplicable => {
                let prior_automatic_retries = store
                    .failure_retries_for_step(&step.id)?
                    .into_iter()
                    .filter(|retry| retry.automatic)
                    .count();
                if prior_automatic_retries == 0 {
                    store.append_failure_retry(&step.id, "", "workflow tests failed", true)?;
                    metadata.update_step(&step.id, |step_meta| {
                        step_meta.reset_for_retry();
                    })?;
                    store.remove_question(&step.id)?;
                    store.write_runtime_metadata_preserving_user_fields(metadata)?;
                    return Ok(StepDisposition::ReworkFrom(step.id.clone()));
                }
            }
        }
    }
    let base_prompt = if classify_failed_test(store, graph, &step.id)?.is_some() {
        "Workflow tests failed. Continue to accept the failed tests artifact, retry/rework, or stop the task."
    } else {
        "Workflow tests failed. Continue to accept the failed tests artifact, retry tests, or stop the task."
    };
    let prompt =
        failed_tests_checkpoint_prompt(store, metadata, graph, &step.id, base_prompt, None);
    reset_descendant_steps_after_checkpoint(store, metadata, graph, &step.id)?;
    queue_checkpoint(
        store,
        metadata,
        step,
        &prompt,
        checkpoint_presentation(step),
    )
}

pub(crate) const GROUP_TESTS_FAILED: &str =
    "Workflow tests failed. Retry or rework the implementation, or stop the task.";

fn failed_tests_checkpoint_prompt(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    tests_step: &str,
    base_prompt: &str,
    notice: Option<&str>,
) -> String {
    let base_prompt = if metadata.in_plan_group() {
        GROUP_TESTS_FAILED
    } else {
        base_prompt
    };
    let mut paragraphs = vec![base_prompt.to_owned()];
    if let Some(notice) = notice.map(str::trim).filter(|notice| !notice.is_empty()) {
        paragraphs.push(notice.to_owned());
    }
    if let Some(warning) = failed_tests_delivery_queue_warning(store, metadata, graph, tests_step) {
        paragraphs.push(warning);
    }
    paragraphs.join("\n\n")
}

fn handle_post_conflict_failed_tests(
    graph: &WorkflowGraph,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    (control, run_options): (&TaskControl, &TaskOptions),
    cwd: &Utf8Path,
    tests_step_id: &str,
    tests: &RunTestsResult,
) -> Result<StepDisposition> {
    let tests_step = graph
        .step(tests_step_id)
        .ok_or_else(|| anyhow!("git tests_step '{tests_step_id}' is missing"))?;
    let tests_value = serde_json::to_value(tests)?;
    // Resume restores this baseline once Tests becomes the latest read-only execution.
    refresh_final_patch_from_worktree(store, metadata, cwd)?;
    // Git owns the command run. Publish its failure in a fresh Tests attempt
    // so the earlier output and elapsed interval remain intact.
    metadata.step_mut(tests_step_id)?.reset_for_retry();
    mark_step_running(store, metadata, tests_step, cwd, None)?;
    metadata
        .step_mut(tests_step_id)?
        .retry_state
        .post_conflict_tests = true;
    complete_step(
        store,
        metadata,
        tests_step,
        &HarnessOutput::Json(tests_value),
    )?;

    if classify_failed_test(store, graph, &tests_step.id)?.is_none() {
        reset_descendant_steps_after_checkpoint(store, metadata, graph, &tests_step.id)?;
        return queue_checkpoint(
            store,
            metadata,
            tests_step,
            "Workflow tests failed after git conflict resolution. Continue to accept the failed tests artifact, retry tests, or stop the task.",
            checkpoint_presentation(tests_step),
        );
    }

    let automatic = control
        .decision(&metadata.workflow_id, tests_step, run_options)
        .automation
        == StepAutomationMode::Automatic;
    handle_failed_tests_step(tests_step, graph, store, metadata, automatic)
}

pub(crate) fn prepare_blocked_resume_rework(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
) -> Result<()> {
    if let Some(plan) = graph.step("plan")
        && difficulty::plan_step(metadata, plan)
        && difficulty::recoverable(store, metadata, plan)?
        && metadata
            .step("plan")
            .is_some_and(|s| s.status == StepStatus::Blocked)
        && (matches!(metadata.status, TaskStatus::Stopped | TaskStatus::Queued)
            || metadata.automatic_split_recovery().is_some())
    {
        metadata.step_mut("plan")?.status = StepStatus::Running;
        return store.write_runtime_metadata_preserving_user_fields(metadata);
    }
    // Preserve the resolver failure until execute_graph can replay original.patch.
    if git_conflict_recovery_step(store, metadata, graph).is_some() {
        return Ok(());
    }
    if metadata
        .steps
        .iter()
        .any(|s| s.status == StepStatus::Blocked && s.retry_state.conflict_review.is_some())
    {
        // A generic reset would detach the review from its replay execution.
        return Ok(());
    }
    if let Some(step_id) = patch_capture_cleanup_recovery_step(metadata, graph) {
        prepare_retryable_blocked_step_resume(store, metadata, graph, &step_id)?;
        return Ok(());
    }
    if let Some(step_id) = stale_head_replay_recovery_step(metadata, graph) {
        prepare_retryable_blocked_step_resume(store, metadata, graph, &step_id)?;
        return Ok(());
    }
    if let Some(step_id) = lifecycle_refresh_replay_failure_recovery_step(store, metadata, graph) {
        prepare_retryable_blocked_step_resume(store, metadata, graph, &step_id)?;
        return Ok(());
    }
    if let Some(step_id) = live_answer_channel_closed_recovery_step(metadata, graph) {
        prepare_retryable_blocked_step_resume(store, metadata, graph, &step_id)?;
        return Ok(());
    }
    prepare_stopped_blocked_step_resume(store, metadata, graph)?;
    Ok(())
}

fn prepare_retryable_blocked_step_resume(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    step_id: &str,
) -> Result<()> {
    let step = graph
        .step(step_id)
        .ok_or_else(|| anyhow!("missing step '{step_id}'"))?;
    metadata.update_step(&step.id, |step_meta| {
        step_meta.reset_for_resume();
    })?;
    store.remove_question(&step.id)?;
    store.set_task_status(metadata, TaskStatus::Queued)
}

pub(crate) fn prepare_stopped_blocked_step_resume(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
) -> Result<()> {
    if !matches!(
        metadata.status,
        TaskStatus::Stopped | TaskStatus::Failed | TaskStatus::Queued
    ) {
        return Ok(());
    }

    let Some(step_id) = graph.topological_order().into_iter().find(|step_id| {
        metadata
            .step(step_id)
            .is_some_and(|step| step.status == StepStatus::Blocked)
    }) else {
        return Ok(());
    };
    let step = graph
        .step(&step_id)
        .ok_or_else(|| anyhow!("missing step '{step_id}'"))?;
    if matches!(step.kind, StepKind::AskUser { .. })
        || step_has_successful_artifact(store, metadata, step)
    {
        return Ok(());
    }

    metadata.update_step(&step.id, |step_meta| {
        step_meta.reset_for_resume();
    })?;
    store.remove_question(&step.id)?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn blocked_step_without_user_action(metadata: &TaskMetadata) -> bool {
    match metadata.status {
        TaskStatus::Blocked => metadata
            .steps
            .iter()
            .any(|step| matches!(step.status, StepStatus::Blocked | StepStatus::Failed)),
        TaskStatus::Queued => metadata
            .steps
            .iter()
            .any(|step| step.status == StepStatus::Blocked),
        _ => false,
    }
}

fn git_conflict_recovery_step(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
) -> Option<String> {
    if !matches!(
        metadata.status,
        TaskStatus::Blocked | TaskStatus::Stopped | TaskStatus::Failed | TaskStatus::Queued
    ) {
        return None;
    }

    metadata
        .steps
        .iter()
        .find(|step| {
            matches!(step.status, StepStatus::Blocked | StepStatus::Failed)
                && is_git_tool_step(graph, &step.id)
                && step.retry_state.conflict_review.is_none()
                && git_step_original_patch_path_for_metadata(store, step).exists()
                && git_step_has_conflict_recovery_evidence(metadata, step)
        })
        .map(|step| step.id.clone())
}

// A retry can have its own execution and question but reuse an older patch.
// Do not cross a successful Git capture or a newer implementation round.
fn remember_git_retry_patch(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    id: &str,
) -> Result<()> {
    let step = metadata.step(id).context("missing Git step")?;
    if metadata.worktree_recovery.is_some()
        && step.retry_state.conflict_review.is_none()
        && !git_step_has_conflict_recovery_evidence(metadata, step)
    {
        metadata.step_mut(id)?.retry_state.git_retry_patch = None;
        return Ok(());
    }
    let lower_bound = git_round_lower_bound(metadata, id);
    let previous = step.retry_state.git_retry_patch;
    // A completed Git execution can itself have replayed an earlier patch.
    let retry_completed = step.status == StepStatus::Completed || previous.is_some();
    let mut patch = None;
    for execution in metadata.step_executions.iter().rev() {
        if execution.sequence <= lower_bound {
            break;
        }
        if execution.step_id != id {
            continue;
        }
        if !retry_completed && execution.outcome == Some(StepStatus::Completed) {
            break;
        }
        let path = store
            .root()
            .join(&execution.execution_dir)
            .join("original.patch");
        if path.try_exists()? {
            anyhow::ensure!(
                path.is_file() && previous.is_none_or(|seq| seq == execution.sequence),
                "Git retry patch changed. Check the saved original.patch before retrying."
            );
            patch = Some(execution.sequence);
            break;
        }
    }
    if previous.is_some()
        || metadata
            .latest_step_execution(id)
            .is_some_and(|e| !e.requests.is_empty())
    {
        anyhow::ensure!(
            patch.is_some(),
            "Git retry needs original.patch. Restore the saved patch or retry the implementation."
        );
    }
    metadata.step_mut(id)?.retry_state.git_retry_patch = patch;
    Ok(())
}

pub(crate) fn is_git_tool_step(graph: &WorkflowGraph, step_id: &str) -> bool {
    graph.step(step_id).is_some_and(|step| {
        matches!(
            step.kind,
            StepKind::Tool {
                tool: ToolSpec::Git { .. }
            }
        )
    })
}

fn step_is_workflow_plan_checkpoint(step: &Step) -> bool {
    step.harness_role == Some(HarnessRole::WorkflowPlan)
        && step.checkpoint_kind() == Some(StepCheckpointKind::WorkflowPlan)
}

pub(crate) fn is_workflow_plan_checkpoint_step(graph: &WorkflowGraph, step_id: &str) -> bool {
    graph
        .step(step_id)
        .is_some_and(step_is_workflow_plan_checkpoint)
}

fn git_round_lower_bound(metadata: &TaskMetadata, step_id: &str) -> u32 {
    let superseded = metadata.plan_member().map_or(0, |p| p.superseded_through);
    let implementation = metadata
        .latest_step_execution(metadata.active_implementation())
        .filter(|e| e.step_id != step_id)
        .map_or(0, |e| e.sequence);
    superseded.max(implementation)
}

fn git_active_conflict_lower_bound(metadata: &TaskMetadata, step_id: &str) -> u32 {
    let completed_git = metadata
        .step_executions
        .iter()
        .filter(|e| e.step_id == step_id && e.outcome == Some(StepStatus::Completed))
        .map(|e| e.sequence)
        .max()
        .unwrap_or(0);
    git_round_lower_bound(metadata, step_id).max(completed_git)
}

fn git_step_original_patch_path(store: &ArtifactStore, step: &Step) -> Utf8PathBuf {
    latest_step_execution_file(store, &step.id, "original.patch")
}

fn git_step_original_patch_path_for_metadata(
    store: &ArtifactStore,
    step: &StepTaskMetadata,
) -> Utf8PathBuf {
    latest_step_execution_file(store, &step.id, "original.patch")
}

fn latest_step_execution_file(
    store: &ArtifactStore,
    step_id: &str,
    file_name: &str,
) -> Utf8PathBuf {
    store
        .read_metadata()
        .ok()
        .and_then(|metadata| {
            let lower_bound = git_active_conflict_lower_bound(&metadata, step_id);
            metadata
                .step_executions
                .iter()
                .rev()
                .filter(|execution| {
                    execution.step_id == step_id && execution.sequence > lower_bound
                })
                .map(|execution| store.root().join(&execution.execution_dir).join(file_name))
                .find(|path| path.exists())
        })
        .unwrap_or_else(|| store.root().join(format!("missing-{file_name}")))
}

fn git_step_has_conflict_recovery_evidence(
    metadata: &TaskMetadata,
    step: &StepTaskMetadata,
) -> bool {
    if step
        .error
        .as_deref()
        .is_some_and(|error| error.to_ascii_lowercase().contains("conflict"))
    {
        return true;
    }
    let lower_bound = git_active_conflict_lower_bound(metadata, &step.id);
    // An earlier Git execution (completed or from a prior rework/subtask round)
    // makes undated legacy artifacts stale unless a current-round resolver exists.
    let has_earlier_git = metadata
        .step_executions
        .iter()
        .any(|execution| execution.step_id == step.id && execution.sequence <= lower_bound);
    let expected_step_id = conflict_resolution_transcript_step_id(&step.id);
    let has_current_resolver = metadata.step_executions.iter().any(|execution| {
        execution.role == Some(HarnessRole::ConflictResolution)
            && execution.step_id == expected_step_id
            && execution.sequence > lower_bound
    });
    step.auxiliary_artifacts.iter().any(|artifact| {
        is_conflict_resolution_artifact(
            &step.id,
            metadata,
            &artifact.path,
            lower_bound,
            has_current_resolver || !has_earlier_git,
        )
    })
}

fn is_conflict_resolution_artifact(
    parent_step_id: &str,
    metadata: &TaskMetadata,
    path: &str,
    lower_bound: u32,
    legacy_allowed: bool,
) -> bool {
    let path = path.replace('\\', "/");
    if path.ends_with("conflict_resolution_output.json")
        || path.ends_with("conflict_resolution_prompt.md")
    {
        return legacy_allowed;
    }
    let Some(file_name) = path.rsplit('/').next() else {
        return false;
    };
    if !matches!(
        file_name,
        CONFLICT_RESOLUTION_PROMPT_FILE | CONFLICT_RESOLUTION_OUTPUT_FILE
    ) {
        return false;
    }
    let expected_step_id = conflict_resolution_transcript_step_id(parent_step_id);
    metadata.step_executions.iter().any(|execution| {
        execution.role == Some(HarnessRole::ConflictResolution)
            && execution.step_id == expected_step_id
            && execution.sequence > lower_bound
            && path == format!("{}/{file_name}", execution.execution_dir)
    })
}

fn reset_descendant_steps_after_checkpoint(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    checkpoint_step: &str,
) -> Result<()> {
    let reset_ids = graph.descendant_step_ids_inclusive(checkpoint_step)?;
    for step_id in reset_ids {
        if step_id == checkpoint_step {
            continue;
        }
        metadata.update_step(&step_id, |step_meta| {
            step_meta.reset_for_retry();
        })?;
        store.remove_question(&step_id)?;
    }
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

pub(crate) fn send_run_started(control: &TaskControl, task_id: Uuid, task_dir: Utf8PathBuf) {
    if let Some(sender) = &control.event_sender {
        let _ = sender.send(TaskEvent::Started { task_id, task_dir });
    }
}

fn send_run_running(control: &TaskControl, task_id: Uuid) {
    if let Some(sender) = &control.event_sender {
        let _ = sender.send(TaskEvent::Running { task_id });
    }
}

fn send_step_started(
    control: &TaskControl,
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
) {
    if let Some(sender) = &control.event_sender {
        let attempt = metadata
            .step(&step.id)
            .map(|step| step.attempts)
            .unwrap_or(1);
        let path = store.attempt_transcript_artifact_path(&step.id, attempt);
        let _ = sender.send(TaskEvent::StepStarted {
            task_id: metadata.id,
            step_id: step.id.clone(),
            worktree: Some(cwd.to_path_buf()),
            transcript_boundary: fs::metadata(&path).map_or(0, |meta| meta.len()),
            transcript_path: Some(path),
        });
    }
}

fn send_step_finished(control: &TaskControl, metadata: &TaskMetadata, step: &Step) {
    let Some(sender) = &control.event_sender else {
        return;
    };
    let Some(step_meta) = metadata.step(&step.id) else {
        return;
    };
    if !matches!(step_meta.status, StepStatus::Completed | StepStatus::Failed) {
        return;
    }
    let _ = sender.send(TaskEvent::StepFinished {
        task_id: metadata.id,
        step_id: step.id.clone(),
        harness: step_meta.harness,
    });
}

fn run_outcome_from_base(base: &Utf8Path, metadata: &TaskMetadata) -> Result<TaskOutcome> {
    let store = ArtifactStore::open(base, metadata.id)?;
    Ok(TaskOutcome::from_store(&store, metadata))
}

pub(crate) fn recoverable_graphless_workflow_task(metadata: &TaskMetadata) -> bool {
    metadata.status == TaskStatus::Stopped
        && matches!(metadata.kind, TaskKind::Workflow)
        && metadata.graph.is_none()
        && metadata.steps.is_empty()
        && metadata.step_executions.is_empty()
        && metadata.input.is_some()
}

fn ensure_existing_workflow_task_can_be_prepared(metadata: &TaskMetadata) -> Result<()> {
    if !matches!(metadata.kind, TaskKind::Workflow) {
        bail!(
            "task '{}' is not a workflow task and cannot be prepared",
            metadata.id
        );
    }
    if metadata.status == TaskStatus::Backlog || recoverable_graphless_workflow_task(metadata) {
        return Ok(());
    }
    bail!(
        "task '{}' is not an eligible backlog or graphless stopped workflow task; current status is {:?}",
        metadata.id,
        metadata.status
    )
}

fn options_with_existing_workflow_metadata(
    mut options: TaskOptions,
    metadata: &TaskMetadata,
) -> TaskOptions {
    if options.depends_on().is_empty() && !metadata.depends_on.is_empty() {
        options = options.with_depends_on(metadata.depends_on.clone());
    }
    if options.labels().is_empty() && !metadata.labels.is_empty() {
        if let Some(source) = metadata.tracker_source.as_ref()
            && source.locally_created
        {
            if let Some(saved) = metadata.runtime_options.as_ref() {
                if !saved.labels().is_empty() {
                    options = options.with_labels(saved.labels().to_vec());
                }
            } else {
                let user_only: Vec<String> = metadata
                    .labels
                    .iter()
                    .filter(|label| {
                        !source
                            .labels
                            .iter()
                            .any(|remote| remote.eq_ignore_ascii_case(label))
                    })
                    .cloned()
                    .collect();
                if !user_only.is_empty() {
                    options = options.with_labels(user_only);
                }
            }
        } else {
            options = options.with_labels(metadata.labels.clone());
        }
    }
    if !options.skip_tracker_creation()
        && metadata
            .runtime_options
            .as_ref()
            .is_some_and(TaskOptions::skip_tracker_creation)
    {
        options = options.with_skip_tracker_creation(true);
    }
    if options.tracker_source().is_none()
        && let Some(source) = metadata.tracker_source.clone()
    {
        options = options.with_tracker_source(source);
    }
    if options.github_source().is_none()
        && let Some(source) = metadata.github_source.clone()
    {
        options = options.with_github_source(source);
    }
    if options.automation_source().is_none()
        && let Some(source) = metadata.automation_source.clone()
    {
        options = options.with_automation_source(source);
    }
    if options.git_delivery().is_none()
        && let Some(delivery) = metadata.git_delivery
    {
        options = options.with_git_delivery(delivery);
    }
    if !options.is_serial() && metadata.serial {
        options = options.with_serial(true);
    }
    options
}

fn shutdown_codex_process_before_worktree_reset(options: &GraphExecutionOptions) -> Result<()> {
    if let Some(owner) = &options.codex_process_owner {
        owner
            .shutdown_worker()
            .context("shutting down Codex app-server before resetting task worktree")?;
    }
    Ok(())
}

// Keep prior commit and PR evidence, but scope it and successful queue
// records to the previous execution before publishing Running.
pub(crate) fn archive_previous_delivery(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
) -> Result<()> {
    if let Some(commit) = metadata.git_commit.take() {
        let succeeded_items = crate::queue::QueueStore::new(store.storage_base()?)
            .list_items_for_drain()?
            .into_iter()
            .filter(|item| {
                item.status == crate::queue::QueueItemStatus::Succeeded
                    && crate::task_delivery::delivery_queue_item_matches(item, metadata.id)
            })
            .map(|item| item.id)
            .collect();
        metadata
            .previous_deliveries
            .push(crate::artifacts::PreviousDelivery {
                commit,
                pull_request: metadata.pull_request.take(),
                succeeded_items,
            });
    }
    Ok(())
}

fn publish_completion(
    graph: &WorkflowGraph,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
) -> Result<()> {
    if metadata.plan_member().is_some() {
        plan_subtasks::check_child(store, metadata)?;
    }
    plan_subtasks::check_delivery(store, metadata)?;
    if let Some(g) = metadata.plan_group() {
        anyhow::ensure!(
            g.phase == crate::artifacts::GroupPhase::Verified && g.integration.is_some(),
            "Integration not verified"
        );
    }
    let standalone = metadata.parent_subtask.is_none()
        && matches!(metadata.kind, TaskKind::Workflow)
        && graph.mutates_target();
    if standalone && metadata.git_commit.is_none() && crate::checkout_gate::has_patch(store)? {
        crate::checkout_gate::register(&store.storage_base()?, metadata)?;
        store.set_task_status(metadata, TaskStatus::CompletedPendingDelivery)
    } else {
        store.set_task_status(metadata, TaskStatus::Completed)?;
        if standalone {
            crate::checkout_gate::finish(&store.storage_base()?, metadata, false)?;
        }
        Ok(())
    }
}

fn finalize_completed_task_delivery(
    base: &Utf8Path,
    mut metadata: TaskMetadata,
) -> Result<TaskMetadata> {
    if metadata.status == TaskStatus::CompletedPendingDelivery {
        let store = ArtifactStore::open(base, metadata.id)?;
        metadata = finalize_pending_task_delivery(base, &store, metadata)?;
    }
    finalize_completed_subtask_parent_delivery(base, &metadata)?;
    Ok(metadata)
}

fn finalize_pending_task_delivery(
    base: &Utf8Path,
    store: &ArtifactStore,
    mut metadata: TaskMetadata,
) -> Result<TaskMetadata> {
    match enqueue_task_delivery_from_metadata(base, &metadata, FINAL_PATCH_SELECTOR) {
        Ok(_) => {
            metadata = store.complete_pending_delivery()?;
        }
        Err(error) => {
            store.append_history_event(
                "delivery_error",
                &format!(
                    "enqueueing delivery for completed task {} failed: {error:#}",
                    metadata.id
                ),
                None,
            )?;
        }
    }
    Ok(metadata)
}

fn finalize_completed_subtask_parent_delivery(
    base: &Utf8Path,
    metadata: &TaskMetadata,
) -> Result<()> {
    let Some(parent) = metadata.parent_subtask.as_ref() else {
        return Ok(());
    };
    if parent.workflow.is_some() {
        return Ok(());
    }
    let parent_store = ArtifactStore::find_from(base, parent.parent_task_id)?;
    let parent_metadata = parent_store.read_metadata()?;
    if parent_metadata.status == TaskStatus::CompletedPendingDelivery
        && parent_store.final_patch_path().exists()
    {
        let _ = finalize_pending_task_delivery(base, &parent_store, parent_metadata)?;
    }
    Ok(())
}

#[cfg(test)]
fn aggregate_subtask_group_status(
    base: &Utf8Path,
    subtasks: Option<&TaskSubtasks>,
) -> Result<Option<TaskStatus>> {
    let Some(subtasks) = subtasks else {
        return Ok(None);
    };
    for child in &subtasks.children {
        let child_store = ArtifactStore::find_from(base, child.task_id)?;
        let child_metadata = child_store.read_metadata()?;
        if child_metadata.status != TaskStatus::Completed {
            return Ok(Some(child_metadata.status));
        }
    }
    Ok(Some(TaskStatus::Completed))
}

fn set_initial_dependency_status(
    base: &Utf8Path,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
) -> Result<()> {
    if metadata.depends_on.is_empty() {
        return Ok(());
    }
    let evaluation = evaluate_task_dependencies(base, metadata);
    if let Some(problem) = evaluation.problem_message() {
        metadata.dependency_blocker = Some(problem);
        blocked_worktree::block(store, metadata, None)?;
    } else if !evaluation.is_satisfied() {
        store.set_task_status(metadata, TaskStatus::WaitingForDependencies)?;
    }
    Ok(())
}

async fn wait_for_run_dependencies(
    base: &Utf8Path,
    store: &ArtifactStore,
    mut metadata: TaskMetadata,
    ready_status: TaskStatus,
    control: &TaskControl,
) -> Result<TaskMetadata> {
    if metadata.in_plan_group() {
        anyhow::ensure!(
            control.tui_owned,
            "Plan subtask execution requires the owning TUI"
        );
        plan_subtasks::baseline(base, &metadata)?;
    }
    if metadata.depends_on.is_empty() {
        return Ok(metadata);
    }

    loop {
        let evaluation = evaluate_task_dependencies(base, &metadata);
        if let Some(problem) = evaluation.problem_message() {
            metadata.dependency_blocker = Some(problem);
            blocked_worktree::block(store, &mut metadata, None)?;
            return Ok(metadata);
        }
        if evaluation.is_satisfied() {
            if metadata.status == TaskStatus::WaitingForDependencies
                || dependency_blocked_without_step_blockers(&metadata)
                || dependency_stopped_without_step_progress(&metadata)
            {
                store.set_task_status(&mut metadata, ready_status)?;
            }
            return Ok(metadata);
        }
        if control.cancellation_token.is_cancelled() {
            store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
            return Ok(metadata);
        }
        if metadata.status != TaskStatus::WaitingForDependencies {
            store.set_task_status(&mut metadata, TaskStatus::WaitingForDependencies)?;
        }
        // The owner must release the slot even if a dependency changed after dispatch.
        if metadata.in_plan_group() {
            return Ok(metadata);
        }

        tokio::select! {
            _ = control.cancellation_token.cancelled() => {
                store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
                return Ok(metadata);
            }
            _ = tokio::time::sleep(DEPENDENCY_POLL_INTERVAL) => {
                metadata = store.read_metadata()?;
            }
        }
    }
}

pub(crate) fn dependency_blocked_without_step_blockers(metadata: &TaskMetadata) -> bool {
    metadata.status == TaskStatus::Blocked
        && !metadata.depends_on.is_empty()
        && !metadata
            .steps
            .iter()
            .any(|step| matches!(step.status, StepStatus::Blocked | StepStatus::Failed))
}

fn blocked_before_step_progress(store: &ArtifactStore, metadata: &TaskMetadata) -> bool {
    metadata.status == TaskStatus::Blocked
        && metadata.depends_on.is_empty()
        && store.root().join(TUI_LAUNCH_MANIFEST).exists()
        && metadata
            .steps
            .iter()
            .all(|step| matches!(step.status, StepStatus::Pending | StepStatus::Skipped))
}

fn stale_head_replay_recovery_step(
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
) -> Option<String> {
    if !matches!(metadata.status, TaskStatus::Blocked | TaskStatus::Queued) {
        return None;
    }

    metadata.steps.iter().find_map(|step_meta| {
        if !matches!(step_meta.status, StepStatus::Blocked | StepStatus::Failed)
            || graph.step(&step_meta.id).is_none()
        {
            return None;
        }
        step_meta
            .error
            .as_deref()
            .filter(|error| is_stale_head_retry_limit_error(error))
            .map(|_| step_meta.id.clone())
    })
}

fn is_stale_head_retry_limit_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("retry limit exceeded")
        && (error.contains("target head changed from")
            || error.contains("target-head changed from"))
}

fn lifecycle_refresh_replay_failure_recovery_step(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
) -> Option<String> {
    if !matches!(metadata.status, TaskStatus::Blocked | TaskStatus::Queued)
        || !task_has_mutating_progress(store, metadata, graph).ok()?
    {
        return None;
    }

    metadata.steps.iter().find_map(|step_meta| {
        if !matches!(step_meta.status, StepStatus::Blocked | StepStatus::Failed) {
            return None;
        }
        let step = graph.step(&step_meta.id)?;
        if !workflow_lifecycle_refresh_applies(step)
            || step_meta.retry_state.conflict_review.is_some()
        {
            return None;
        }
        step_meta
            .error
            .as_deref()
            .filter(|error| is_lifecycle_refresh_replay_failure_error(error))
            .map(|_| step_meta.id.clone())
    })
}

fn is_lifecycle_refresh_replay_failure_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("workflow lifecycle refresh patch replay failed")
        || error.contains("strict read-only durable patch restoration failed")
        || error.contains("workflow lifecycle refresh conflict-resolution harness reported")
        || error.contains("conflicts remain after ai resolution attempt")
}

fn live_answer_channel_closed_recovery_step(
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
) -> Option<String> {
    if !matches!(metadata.status, TaskStatus::Blocked | TaskStatus::Queued) {
        return None;
    }

    metadata.steps.iter().find_map(|step_meta| {
        if !matches!(step_meta.status, StepStatus::Blocked | StepStatus::Failed) {
            return None;
        }
        let step = graph.step(&step_meta.id)?;
        if !matches!(step.kind, StepKind::Harness) {
            return None;
        }
        step_meta
            .error
            .as_deref()
            .filter(|error| is_live_answer_channel_closed_error(error))
            .map(|_| step_meta.id.clone())
    })
}

fn patch_capture_cleanup_recovery_step(
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
) -> Option<String> {
    if !matches!(metadata.status, TaskStatus::Blocked | TaskStatus::Queued) {
        return None;
    }
    metadata.steps.iter().find_map(|step_meta| {
        if !matches!(step_meta.status, StepStatus::Blocked | StepStatus::Failed)
            || graph.step(&step_meta.id).is_none()
        {
            return None;
        }
        step_meta
            .error
            .as_deref()
            .filter(|error| error.contains("patch capture rejected"))
            .map(|_| step_meta.id.clone())
    })
}

fn normalize_live_question_cancellation(
    result: Result<HarnessResponse>,
    cancelled: bool,
) -> Result<HarnessResponse> {
    result.map_err(|error| {
        if cancelled
            && matches!(
                error.root_cause().to_string().as_str(),
                USER_ABORT_ERROR
                    | "live harness answer channel closed"
                    | "live answer channel closed"
                    | "live harness answer receiver closed"
                    | "live answer receiver closed"
                    | "workflow answer channel closed"
            )
        {
            anyhow!(USER_ABORT_ERROR)
        } else {
            error
        }
    })
}

fn is_live_answer_channel_closed_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("live harness answer channel closed")
        || error.contains("live answer channel closed")
        || error.contains("live harness answer receiver closed")
        || error.contains("live answer receiver closed")
}

pub(crate) fn actionable_blocked_task_recovery(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
) -> Option<ActionableBlockedTaskRecovery> {
    if metadata.status != TaskStatus::Blocked {
        return None;
    }
    if metadata.automatic_split_recovery().is_some() {
        return Some(ActionableBlockedTaskRecovery::AutomaticPlanSplit);
    }
    if metadata
        .plan_group()
        .is_some_and(|g| g.pause.is_some() && g.awaiting_integration())
        || dependency_blocked_without_step_blockers(metadata)
    {
        return Some(ActionableBlockedTaskRecovery::Dependency);
    }
    // Editing a saved task invalidates downstream checks, including the
    // original blocker. Resume at the pending checks with the saved files.
    if blocked_before_step_progress(store, metadata)
        || (metadata.worktree_recovery.is_some()
            && metadata.steps.iter().any(|s| {
                s.status == StepStatus::Completed
                    && s.harness.is_some()
                    && s.mode == StepMode::Mutating
            })
            && metadata
                .steps
                .iter()
                .any(|s| s.status == StepStatus::Pending)
            && metadata.steps.iter().all(|s| {
                matches!(
                    s.status,
                    StepStatus::Pending | StepStatus::Completed | StepStatus::Skipped
                )
            }))
    {
        return Some(ActionableBlockedTaskRecovery::PreExecution);
    }
    let graph = &metadata.runtime_graph()?;
    if let Some(step_id) = stale_head_replay_recovery_step(metadata, graph) {
        return Some(ActionableBlockedTaskRecovery::StaleHeadReplay { step_id });
    }
    if let Some(step_id) = lifecycle_refresh_replay_failure_recovery_step(store, metadata, graph) {
        return Some(ActionableBlockedTaskRecovery::LifecycleRefreshReplayFailure { step_id });
    }
    if let Some(step_id) = live_answer_channel_closed_recovery_step(metadata, graph) {
        return Some(ActionableBlockedTaskRecovery::LiveAnswerChannelClosed { step_id });
    }
    if let Some(step_id) = patch_capture_cleanup_recovery_step(metadata, graph) {
        return Some(ActionableBlockedTaskRecovery::PatchCaptureCleanup { step_id });
    }
    for step_meta in &metadata.steps {
        if !matches!(step_meta.status, StepStatus::Blocked | StepStatus::Failed) {
            continue;
        }
        let Some(step) = graph.step(&step_meta.id) else {
            continue;
        };
        if conflict_scope::pending(metadata, &step.id) {
            return Some(ActionableBlockedTaskRecovery::Checkpoint {
                step_id: step.id.clone(),
                presentation: UserQuestionPresentation::ConflictScopeApproval {
                    step: step.id.clone(),
                },
            });
        }
        if step_meta.retry_state.conflict_review.is_some() {
            continue;
        }
        if git_conflict_resolution_result_path(store, &step.id).exists()
            && is_git_tool_step(graph, &step.id)
            && git_step_original_patch_path_for_metadata(store, step_meta).exists()
        {
            return Some(ActionableBlockedTaskRecovery::Checkpoint {
                step_id: step.id.clone(),
                presentation: UserQuestionPresentation::GitConflictResolution {
                    step: step.id.clone(),
                },
            });
        }
        if let Ok(Some(approval)) = blocked_checkpoint_step(store, metadata, graph, step) {
            return Some(ActionableBlockedTaskRecovery::Checkpoint {
                step_id: step.id.clone(),
                presentation: approval.presentation(),
            });
        }
    }
    git_conflict_recovery_step(store, metadata, graph)
        .map(|step_id| ActionableBlockedTaskRecovery::GitConflictRecovery { step_id })
        .or_else(|| {
            metadata
                .worktree_recovery_error
                .as_ref()
                .map(|_| ActionableBlockedTaskRecovery::PreExecution)
        })
}

fn dependency_wait_returned_terminal(metadata: &TaskMetadata) -> bool {
    dependency_stopped_without_step_progress(metadata)
        || dependency_blocked_without_step_blockers(metadata)
}

fn dependency_stopped_without_step_progress(metadata: &TaskMetadata) -> bool {
    metadata.status == TaskStatus::Stopped
        && !metadata.depends_on.is_empty()
        && metadata
            .steps
            .iter()
            .all(|step| matches!(step.status, StepStatus::Pending | StepStatus::Skipped))
}

// Both an explicit retry and feedback after fallback replace the original Plan.
// Keep the execution history, including attempts of an earlier, now ineligible Replan.
fn invalidate_plan_decisions(metadata: &mut TaskMetadata) {
    if metadata.workflow_id != "plan_implement_review"
        || metadata.latest_step_execution("refactor").is_some()
    {
        return;
    }
    metadata.steps.retain(|step| {
        step.id != "replan" && (step.id != "refactor" || step.status != StepStatus::Pending)
    });
    if let Some(plan) = metadata.steps.iter_mut().find(|s| s.id == "plan") {
        plan.retry_state.planning_revision = None;
    }
    if let Some(options) = &mut metadata.runtime_options {
        options.refactor_override = None;
    }
}

fn planning_markdown(store: &ArtifactStore, meta: &TaskMetadata, id: &str) -> Result<String> {
    let execution = meta
        .latest_step_execution(id)
        .context("Missing planning execution")?;
    let step = meta.step(id).context("Missing planning step")?;
    let expected = Utf8Path::new(&execution.execution_dir).join(format!("{id}.md"));
    anyhow::ensure!(
        step.attempts == execution.attempt
            && step.artifact.as_deref().map(Utf8Path::new) == Some(expected.as_path()),
        "Planning artifact changed. Reopen the approval."
    );
    store.read_markdown_artifact(id)
}

fn validate_replan_execution(metadata: &TaskMetadata) -> Result<()> {
    let original = metadata
        .latest_step_execution("plan")
        .context("Missing Plan")?;
    let revised = metadata
        .latest_step_execution("replan")
        .context("Missing Replan")?;
    let current = metadata.step("replan").context("Missing Replan step")?;
    anyhow::ensure!(
        current.retry_state.original_plan == Some(original.sequence)
            && current.attempts == revised.attempt
            && revised.sequence > original.sequence
            && metadata.step("plan").is_some_and(
                |s| s.status == StepStatus::Completed && s.attempts == original.attempt
            ),
        "Planning execution changed. Reopen the approval."
    );
    Ok(())
}

impl TaskRunner {
    #[allow(clippy::too_many_arguments)]
    async fn finish_replan(
        &self,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        step: &Step,
        artifact: String,
        markdown: String,
        automation: StepAutomationMode,
        control: &TaskControl,
        storage_base: &Utf8Path,
    ) -> Result<StepDisposition> {
        validate_replan_execution(metadata)?;
        metadata.update_step(&step.id, |s| s.mark_completed(artifact))?;
        update_completed_step_task_title(metadata, step, &HarnessOutput::Markdown(markdown));
        if automation == StepAutomationMode::Manual {
            return queue_checkpoint(store, metadata, step, "", checkpoint_presentation(step));
        }
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
        self.sync_approved_plan_step_warnings(store, metadata, &step.id, control, storage_base)
            .await?;
        Ok(StepDisposition::Continue)
    }
}

fn initial_steps(graph: &WorkflowGraph) -> Vec<StepTaskMetadata> {
    graph
        .steps()
        .iter()
        .filter(|step| {
            !matches!(
                step.harness_role,
                Some(HarnessRole::Refactor | HarnessRole::Replan)
            )
        })
        .map(StepTaskMetadata::pending)
        .collect()
}

fn materialize_refactor(
    store: &ArtifactStore,
    meta: &mut TaskMetadata,
    options: &GraphExecutionOptions,
) -> Result<bool> {
    let changed = resolve_refactor(meta)?;
    if changed {
        reconcile_pinned_skill_sources(
            Some(&meta.target.clone()),
            &meta.runtime_graph().context("missing graph")?,
            &options.run_options,
            &options.harness_config,
            &options.model_catalog,
            meta,
            None,
        )?;
        store.write_runtime_metadata_preserving_user_fields(meta)?;
    }
    Ok(changed)
}

fn resolve_refactor(meta: &mut TaskMetadata) -> Result<bool> {
    if meta.workflow_id != "plan_implement_review"
        || meta
            .step("replan")
            .is_some_and(|s| !matches!(s.status, StepStatus::Completed | StepStatus::Skipped))
        || meta.step("refactor").is_some()
        || meta.latest_step_execution("tests").is_some()
        || meta
            .step("plan")
            .is_none_or(|s| s.status != StepStatus::Completed)
    {
        return Ok(false);
    }
    let Some(step) = meta.graph.as_ref().and_then(|g| g.step("refactor")) else {
        return Ok(false);
    };
    let opts = meta.runtime_options.as_ref().context("missing options")?;
    if !opts.refactor_enabled(difficulty::current(meta)) {
        return Ok(false);
    }
    let index = meta
        .steps
        .iter()
        .position(|s| s.id == "tests")
        .context("missing Tests")?;
    let mut pending = StepTaskMetadata::pending(step);
    pending.attempts = meta
        .step_executions
        .iter()
        .filter(|e| e.step_id == "refactor")
        .map(|e| e.attempt)
        .max()
        .unwrap_or_default();
    meta.steps.insert(index, pending);
    Ok(true)
}

fn should_run_step(metadata: &TaskMetadata, step_id: &str, retry_step: Option<&str>) -> bool {
    if step_id == "refactor"
        && metadata.workflow_id == "plan_implement_review"
        && metadata.step(step_id).is_none()
    {
        return false;
    }
    match retry_step {
        Some(retry_id) => {
            step_id == retry_id
                || metadata
                    .step(step_id)
                    .is_some_and(|step| !is_terminal_step_status(step.status))
        }
        None => metadata
            .step(step_id)
            .is_none_or(|step| !is_terminal_step_status(step.status)),
    }
}

fn scheduled_tests<'a>(
    graph: &'a WorkflowGraph,
    metadata: &'a TaskMetadata,
) -> Option<&'a [Vec<String>]> {
    let tests = workflow_tests_step(graph)?;
    should_run_step(metadata, &tests.id, None).then(|| configured_tests(tests, metadata))
}

fn configured_tests<'a>(tests: &'a Step, metadata: &'a TaskMetadata) -> &'a [Vec<String>] {
    let Some(ToolSpec::RunTests { commands }) = tests.tool_spec() else {
        return &[];
    };
    metadata
        .runtime_options
        .as_ref()
        .and_then(|options| options.run_test_commands_for_step(&tests.id))
        .unwrap_or(commands)
}

fn is_terminal_step_status(status: StepStatus) -> bool {
    matches!(status, StepStatus::Completed | StepStatus::Skipped)
}

fn stop_run(store: &ArtifactStore, metadata: &mut TaskMetadata) -> Result<()> {
    store.set_task_status(metadata, TaskStatus::Stopped)
}

fn record_step_block_diagnostic(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step_id: &str,
    message: &str,
) -> Result<()> {
    let message = redact_secrets(message);
    store.append_stderr_log(step_id, &format!("{message}\n"))?;
    let attempt = metadata
        .step(step_id)
        .map(|step| step.attempts.max(1))
        .unwrap_or(1);
    store.append_attempt_transcript_segment(
        step_id,
        attempt,
        TranscriptStreamKind::Stderr,
        &format!("{message}\n"),
    )?;
    Ok(())
}

fn stop_step_for_provider_rate_limit(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    harness: HarnessKind,
    worktree: Option<&Utf8Path>,
    details: &ProviderRateLimitDetails,
) -> Result<ProviderRateLimitStop> {
    let message = details.stop_message();
    let auxiliary_plan = step_id == "plan"
        && metadata
            .latest_step_execution(step_id)
            .is_some_and(|e| e.difficulty.is_some() || e.labeling.is_some());
    metadata.update_step(step_id, |step_meta| {
        if !auxiliary_plan {
            step_meta.harness = Some(harness);
        }
        if step_meta.worktree.is_none()
            && let Some(worktree) = worktree
        {
            step_meta.worktree = Some(worktree.to_path_buf());
        }
        step_meta.mark_blocked(message.clone());
    })?;
    store.append_stderr_log(step_id, &format!("{message}\n"))?;
    let attempt = metadata
        .step(step_id)
        .map(|step| step.attempts.max(1))
        .unwrap_or(1);
    store.append_attempt_transcript_segment(
        step_id,
        attempt,
        TranscriptStreamKind::Stderr,
        &format!("{message}\n"),
    )?;
    store.set_task_status(metadata, TaskStatus::Stopped)?;
    Ok(ProviderRateLimitStop::new(message))
}

fn fail_step(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    message: String,
) -> Result<()> {
    metadata.update_step(step_id, |step_meta| {
        step_meta.mark_failed(message);
    })?;
    stop_run(store, metadata)
}

#[allow(clippy::too_many_arguments)]
fn implement_preflight_fast_path_ready(
    step: &Step,
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    replay: &PatchReplay,
    review_input: Option<&[u8]>,
    delivery_rework: Option<u32>,
    saved_retry_patch: Option<&[u8]>,
    repo: &GitRepo,
    cwd: &Utf8Path,
) -> Result<bool> {
    if review_input.is_some()
        || replay.pending.is_some()
        || delivery_rework.is_some()
        || saved_retry_patch.is_some()
    {
        return Ok(false);
    }
    if !GitRepo::conflicted_paths_at(cwd)?.is_empty() {
        return Ok(false);
    }
    if GitRepo::head_sha_at(cwd)? != repo.head_sha()? {
        return Ok(false);
    }
    Ok(plan_initial_patch_ready(step, store, metadata, cwd))
}

fn plan_initial_patch_ready(
    step: &Step,
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    cwd: &Utf8Path,
) -> bool {
    if step.id != metadata.active_implementation()
        || !plan_subtasks::before_first_mutation(metadata)
    {
        return true;
    }
    let patch = match plan_subtasks::initial_patch(store, metadata) {
        Ok(patch) => patch,
        Err(_) => return false,
    };
    if crate::git::is_blank_patch(&patch) {
        return true;
    }
    GitRepo::check_reverse_patch_applied_at(cwd, &patch).unwrap_or(false)
}

fn read_optional_preflight_patch(path: &Utf8Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(patch) => Ok(Some(patch)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(error).with_context(|| format!("reading original preflight patch {path}"))
        }
    }
}

fn mark_step_running(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
    harness: Option<HarnessKind>,
) -> Result<()> {
    let (attempt, started_at) = {
        let step_meta = metadata.step_mut(&step.id)?;
        step_meta.harness = harness;
        step_meta.mark_running(Some(cwd.to_path_buf()));
        (
            step_meta.attempts,
            step_meta.started_at.unwrap_or_else(OffsetDateTime::now_utc),
        )
    };
    let retry_patch = if workflow_implement_preflight_applies(step)
        && let Some(previous) = metadata.latest_step_execution(&step.id)
    {
        let dir = store.root().join(&previous.execution_dir);
        let phase = dir.join(PENDING_CONFLICT);
        if phase.try_exists()? {
            let saved: PendingPatchConflict = read_json(&phase)?;
            Some(
                saved
                    .read_original_patch(&phase)?
                    .context("missing original implementation preflight patch")?,
            )
        } else {
            read_optional_preflight_patch(&dir.join(RETRY_PREFLIGHT_PATCH))?
        }
    } else {
        None
    };
    metadata.record_step_execution_start(&step.id, attempt, started_at);
    if let Some(patch) = retry_patch {
        let execution = metadata
            .latest_step_execution(&step.id)
            .expect("started step");
        crate::artifacts::write_atomic_bytes(
            store
                .root()
                .join(&execution.execution_dir)
                .join(RETRY_PREFLIGHT_PATCH),
            &patch,
        )?;
    }
    metadata.touch();
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn mark_step_resumed_running(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
    harness: Option<HarnessKind>,
) -> Result<()> {
    metadata.update_step(&step.id, |step_meta| {
        step_meta.harness = harness;
        step_meta.status = StepStatus::Running;
        step_meta.error = None;
        step_meta.completed_at = None;
        if step_meta.started_at.is_none() {
            step_meta.started_at = Some(OffsetDateTime::now_utc());
        }
        step_meta.worktree = Some(cwd.to_path_buf());
    })?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn complete_step(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    output: &HarnessOutput,
) -> Result<()> {
    write_completed_artifact(store, metadata, step, output)?;
    if metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
        let pending = match step.id.as_str() {
            "tests" => output.as_json()?["passed"] == false,
            "review" => parse_review_artifact(step, output.as_json()?.clone())?
                .is_blocking(review_minimum(metadata)),
            _ => false,
        };
        metadata.step_mut(&step.id)?.retry_state.pending_rework = pending;
    }
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn git_conflict_resolution_continuation_pending(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step_id: &str,
) -> Result<bool> {
    if !metadata
        .step(step_id)
        .is_some_and(|step| step.status == StepStatus::Running)
    {
        return Ok(false);
    }
    let Some(execution) = metadata.latest_step_execution(step_id) else {
        return Ok(false);
    };
    let path = store
        .root()
        .join(&execution.execution_dir)
        .join(GIT_CONFLICT_CONTINUATION_FILE);
    if !path.try_exists()? {
        return Ok(false);
    }
    read_json::<GitConflictResolutionContinuation>(path)?;
    Ok(true)
}

fn conflict_resolution_transcript_step_id(parent_step_id: &str) -> String {
    format!("{parent_step_id}_conflict_resolution")
}

fn validate_resolver_output(
    value: &Value,
    schema: &Value,
    conflicts: &[String],
) -> Result<ConflictResolutionResult> {
    validate_json(value, schema)?;
    let parsed = serde_json::from_value(value.clone())?;
    validate_conflict_resolution_contract(&parsed, conflicts)
        .map_err(|error| anyhow!("{}", crate::log_redaction::scrub_images(&error)))?;
    Ok(parsed)
}

fn conflict_resolution_display_label(parent_step_id: &str) -> String {
    format!("{parent_step_id}-conflict-resolution")
}

fn next_artifact_execution_attempt(metadata: &TaskMetadata, step_id: &str) -> u32 {
    metadata
        .step_executions
        .iter()
        .filter(|record| record.step_id == step_id)
        .map(|record| record.attempt)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

fn begin_conflict_resolution_execution(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
) -> Result<(String, u32, u32)> {
    let step_id = conflict_resolution_transcript_step_id(parent_step_id);
    let attempt = next_artifact_execution_attempt(metadata, &step_id);
    let sequence = metadata.record_artifact_execution_start(
        &step_id,
        attempt,
        Some(HarnessRole::ConflictResolution),
        Some(conflict_resolution_display_label(parent_step_id)),
        Vec::new(),
        OffsetDateTime::now_utc(),
    );
    store.write_runtime_metadata_preserving_user_fields(metadata)?;
    let transcript_path = store.ensure_attempt_transcript_artifact(&step_id, attempt)?;
    metadata.add_step_execution_artifact_path(sequence, transcript_path);
    store.write_runtime_metadata_preserving_user_fields(metadata)?;
    Ok((step_id, attempt, sequence))
}

fn conflict_resolution_execution_step_attempt(
    metadata: &TaskMetadata,
    execution_sequence: u32,
) -> Result<(String, u32)> {
    metadata
        .step_executions
        .iter()
        .find(|execution| execution.sequence == execution_sequence)
        .map(|execution| (execution.step_id.clone(), execution.attempt))
        .ok_or_else(|| anyhow!("missing conflict-resolution execution {execution_sequence}"))
}

fn record_conflict_resolution_prompt_artifact(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    execution_sequence: u32,
    prompt: &str,
) -> Result<String> {
    let path = store.write_execution_prompt(execution_sequence, prompt)?;
    record_conflict_resolution_artifact_path(
        store,
        metadata,
        parent_step_id,
        execution_sequence,
        CONFLICT_RESOLUTION_PROMPT_FILE,
        StepAuxiliaryArtifactKind::Prompt,
        path,
    )
}

fn record_conflict_resolution_output_artifact<T: Serialize>(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    execution_sequence: u32,
    value: &T,
) -> Result<String> {
    let path = store.write_execution_json_output(execution_sequence, value)?;
    record_conflict_resolution_artifact_path(
        store,
        metadata,
        parent_step_id,
        execution_sequence,
        CONFLICT_RESOLUTION_OUTPUT_FILE,
        StepAuxiliaryArtifactKind::Output,
        path,
    )
}

#[allow(clippy::too_many_arguments)]
fn record_conflict_resolution_text_artifact(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    transcript_step_id: &str,
    transcript_attempt: u32,
    execution_sequence: u32,
    file_name: &str,
    text: &str,
    kind: StepAuxiliaryArtifactKind,
) -> Result<String> {
    let path = store.write_attempt_auxiliary_text_artifact(
        transcript_step_id,
        transcript_attempt,
        file_name,
        text,
    )?;
    record_conflict_resolution_artifact_path(
        store,
        metadata,
        parent_step_id,
        execution_sequence,
        file_name,
        kind,
        path,
    )
}

fn record_conflict_resolution_json_artifact<T: Serialize>(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    execution_sequence: u32,
    file_name: &str,
    value: &T,
    kind: StepAuxiliaryArtifactKind,
) -> Result<String> {
    let (transcript_step_id, transcript_attempt) =
        conflict_resolution_execution_step_attempt(metadata, execution_sequence)?;
    let path = store.write_attempt_auxiliary_json_artifact(
        &transcript_step_id,
        transcript_attempt,
        file_name,
        value,
    )?;
    record_conflict_resolution_artifact_path(
        store,
        metadata,
        parent_step_id,
        execution_sequence,
        file_name,
        kind,
        path,
    )
}

#[allow(clippy::too_many_arguments)]
fn record_conflict_resolution_artifact_path(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    parent_step_id: &str,
    execution_sequence: u32,
    file_name: &str,
    kind: StepAuxiliaryArtifactKind,
    path: String,
) -> Result<String> {
    metadata.ensure_step_auxiliary_artifact(parent_step_id, file_name, path.clone(), kind)?;
    metadata.add_step_execution_artifact_path(execution_sequence, path.clone());
    store.write_runtime_metadata_preserving_user_fields(metadata)?;
    Ok(path)
}

fn latest_conflict_resolution_execution_sequence(
    metadata: &TaskMetadata,
    parent_step_id: &str,
) -> Option<u32> {
    let step_id = conflict_resolution_transcript_step_id(parent_step_id);
    let lower_bound = git_active_conflict_lower_bound(metadata, parent_step_id);
    metadata
        .step_executions
        .iter()
        .rev()
        .find(|execution| {
            execution.step_id == step_id
                && execution.role == Some(HarnessRole::ConflictResolution)
                && execution.sequence > lower_bound
        })
        .map(|execution| execution.sequence)
}

fn complete_conflict_resolution_execution(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    execution_sequence: u32,
) -> Result<()> {
    metadata.complete_step_execution(execution_sequence, OffsetDateTime::now_utc());
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn target_head_changed(repo: &GitRepo, expected: &str) -> Result<Option<String>> {
    let actual = repo.head_sha()?;
    Ok((actual != expected).then_some(actual))
}

fn validate_resolved_index(cwd: &Utf8Path, target_head: &str) -> Result<()> {
    let remaining = GitRepo::conflicted_paths_at(cwd)?;
    if !remaining.is_empty() {
        bail!(
            "conflicts remain after AI resolution attempt: {}",
            remaining.join(", ")
        );
    }
    GitRepo::ensure_head_at(cwd, target_head, "workflow resolver worktree")
}

fn validate_workflow_conflict_resolution(
    cwd: &Utf8Path,
    target_head: &str,
    touched_paths: &BTreeSet<String>,
) -> Result<()> {
    validate_resolved_index(cwd, target_head)?;
    GitRepo::validate_changed_paths_in_scope(cwd, touched_paths)?;
    Ok(())
}

fn record_git_conflict_resolution_checkpoint(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
    resolution: &ConflictResolutionResult,
    conflicts: &[String],
) -> Result<()> {
    record_git_conflict_resolution_checkpoint_with_collector(
        store,
        metadata,
        step,
        cwd,
        resolution,
        conflicts,
        git_conflict_resolution_file_line_stats,
    )
}

fn record_git_conflict_resolution_checkpoint_with_collector<F>(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    cwd: &Utf8Path,
    resolution: &ConflictResolutionResult,
    conflicts: &[String],
    collect_line_stats: F,
) -> Result<()>
where
    F: FnOnce(&Utf8Path, &str) -> Result<Vec<ImplementationFileLineStats>>,
{
    let status_porcelain = crate::git::conflict_status(cwd)?;
    let file_line_stats = collect_line_stats(cwd, &status_porcelain).ok();
    let body = GitConflictResolutionCheckpoint {
        summary: resolution.summary.clone(),
        originally_conflicted_paths: conflicts.to_vec(),
        status_porcelain,
        file_line_stats,
    };
    record_step_auxiliary_json(
        store,
        metadata,
        &step.id,
        GIT_CONFLICT_RESULT_FILE,
        &body,
        StepAuxiliaryArtifactKind::Output,
    )?;
    Ok(())
}

fn git_conflict_resolution_file_line_stats(
    cwd: &Utf8Path,
    status_porcelain: &str,
) -> Result<Vec<ImplementationFileLineStats>> {
    if status_porcelain.trim().is_empty() {
        return Ok(Vec::new());
    }
    let diff = head_diff_maps(cwd)?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    for line in status_porcelain
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        let row = crate::git::parse_git_conflict_status_row(line);
        let status_old_path = row.original_path;
        let Some(new_path) = row.destination_path else {
            continue;
        };
        let old_path = status_old_path.unwrap_or_else(|| {
            diff.old_path_by_new_path
                .get(&new_path)
                .cloned()
                .unwrap_or_else(|| new_path.clone())
        });
        if new_path.ends_with('/') || cwd.join(&new_path).is_dir() {
            continue;
        }
        pairs.push((old_path, new_path));
    }
    let mut specs = Vec::new();
    let indices = pairs
        .iter()
        .map(|(old_path, _)| {
            let oid = diff.old_oid_by_path.get(old_path)?;
            if oid.is_empty() {
                return None;
            }
            specs.push(oid.clone());
            Some(specs.len() - 1)
        })
        .collect::<Vec<_>>();
    let objects = crate::git::cat_file_batch_at(
        cwd,
        &specs,
        u64::MAX,
        crate::bounded_process::LOCAL_GIT_TIMEOUT,
    )
    .unwrap_or_default();
    let mut stats = Vec::new();
    for ((_, new_path), index) in pairs.iter().zip(indices) {
        let old_lines = match index.and_then(|index| objects.get(index)) {
            Some(crate::git::BatchObject::Object { bytes, .. }) => {
                match crate::git::bytes_to_text_lines(bytes.clone()) {
                    Some(lines) => lines,
                    None => continue,
                }
            }
            _ => Vec::new(),
        };
        let Some(new_lines) = read_worktree_text_lines(cwd, new_path) else {
            continue;
        };
        stats.push(crate::git::implementation_file_line_stats_from_lines(
            new_path, &old_lines, &new_lines,
        ));
    }
    Ok(stats)
}

fn ensure_step_attempt_transcript_artifact(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    attempt: u32,
) -> Result<()> {
    let path = store.ensure_attempt_transcript_artifact(step_id, attempt)?;
    metadata.ensure_step_auxiliary_artifact(
        step_id,
        format!("attempt-{attempt:02}/transcript.md"),
        path,
        StepAuxiliaryArtifactKind::Transcript,
    )?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn transcript_stream_capture_for_attempt(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
) -> Result<TranscriptStreamCapture> {
    let mut capture = TranscriptStreamCapture::default();
    let path = store.attempt_transcript_artifact_path(step_id, attempt);
    if path.exists() {
        let source = fs::read_to_string(&path)
            .with_context(|| format!("reading attempt transcript {path}"))?;
        if transcript_source_has_semantic_markers(&source) {
            capture.mark_semantic_transcript_seen();
        }
    }
    Ok(capture)
}

fn append_unstreamed_response_transcript_segments(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    stream_capture: &TranscriptStreamCapture,
    response: &HarnessResponse,
) -> Result<()> {
    let (stdout_log, stderr_log) = store.read_log_tails(step_id)?;
    let stdout = if response.stdout.is_empty() {
        transcript_stdout_for_stream(&stdout_log, response)
    } else {
        transcript_stdout_for_response(&response.stdout, response)
    };
    append_attempt_transcript_segment_if_not_streamed(
        store,
        step_id,
        attempt,
        stream_capture,
        TranscriptStreamKind::Stdout,
        &stdout,
    )?;
    let stderr_source = if response.stderr.is_empty() {
        stderr_log.as_str()
    } else {
        response.stderr.as_str()
    };
    let stderr = transcript_stderr_for_harness_response(
        stderr_source,
        response.output.as_ref().and_then(HarnessOutput::json),
    );
    append_attempt_transcript_segment_if_not_streamed(
        store,
        step_id,
        attempt,
        stream_capture,
        TranscriptStreamKind::Stderr,
        &stderr,
    )?;
    Ok(())
}

fn append_response_transcript_segments_if_not_streamed(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    stream_capture: &TranscriptStreamCapture,
    response: &HarnessResponse,
) -> Result<()> {
    let stdout = transcript_stdout_for_response(&response.stdout, response);
    append_attempt_transcript_segment_if_not_streamed(
        store,
        step_id,
        attempt,
        stream_capture,
        TranscriptStreamKind::Stdout,
        &stdout,
    )?;
    let stderr = transcript_stderr_for_harness_response(
        &response.stderr,
        response.output.as_ref().and_then(HarnessOutput::json),
    );
    append_attempt_transcript_segment_if_not_streamed(
        store,
        step_id,
        attempt,
        stream_capture,
        TranscriptStreamKind::Stderr,
        &stderr,
    )
}

fn append_harness_log_transcript_segments_if_not_streamed(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    stream_capture: &TranscriptStreamCapture,
) -> Result<()> {
    let (stdout, stderr) = store.read_log_tails(step_id)?;
    append_attempt_transcript_segment_if_not_streamed(
        store,
        step_id,
        attempt,
        stream_capture,
        TranscriptStreamKind::Stdout,
        &stdout,
    )?;
    let stderr = transcript_stderr_for_harness_response(&stderr, None);
    append_attempt_transcript_segment_if_not_streamed(
        store,
        step_id,
        attempt,
        stream_capture,
        TranscriptStreamKind::Stderr,
        &stderr,
    )
}

fn append_attempt_transcript_segment_if_not_streamed(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    stream_capture: &TranscriptStreamCapture,
    kind: TranscriptStreamKind,
    text: &str,
) -> Result<()> {
    if stream_capture.has_semantic_stream() {
        return Ok(());
    }
    let text = stream_capture.unstreamed_text(kind, text);
    append_attempt_transcript_stream_text(store, step_id, attempt, stream_capture, kind, &text)
}

fn append_attempt_transcript_stream_text(
    store: &ArtifactStore,
    step_id: &str,
    attempt: u32,
    stream_capture: &TranscriptStreamCapture,
    kind: TranscriptStreamKind,
    text: &str,
) -> Result<()> {
    if text.trim().is_empty() {
        return Ok(());
    }
    if stream_capture.has_semantic() {
        store.append_attempt_transcript_event(
            step_id,
            attempt,
            &TranscriptEvent::tool_output(
                Some(format!("harness/{}", kind.label())),
                Some("harness".to_owned()),
                text.to_owned(),
            ),
        )?;
    } else {
        store.append_attempt_transcript_segment(step_id, attempt, kind, text)?;
    }
    Ok(())
}

fn record_harness_final_prompt(
    store: &ArtifactStore,
    step_id: &str,
    response: &HarnessResponse,
) -> Result<()> {
    if let Some(prompt) = response.final_prompt.as_deref() {
        store.write_prompt(step_id, prompt)?;
    }
    Ok(())
}

fn record_step_auxiliary_text(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    file_name: &str,
    text: &str,
    kind: StepAuxiliaryArtifactKind,
) -> Result<String> {
    let path = store.write_step_auxiliary_text_artifact(step_id, file_name, text)?;
    metadata.ensure_step_auxiliary_artifact(step_id, file_name, path.clone(), kind)?;
    store.write_runtime_metadata_preserving_user_fields(metadata)?;
    Ok(path)
}

fn record_step_auxiliary_json<T: Serialize>(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    file_name: &str,
    value: &T,
    kind: StepAuxiliaryArtifactKind,
) -> Result<String> {
    let path = store.write_step_auxiliary_json_artifact(step_id, file_name, value)?;
    metadata.ensure_step_auxiliary_artifact(step_id, file_name, path.clone(), kind)?;
    store.write_runtime_metadata_preserving_user_fields(metadata)?;
    Ok(path)
}

fn record_read_only_worktree_warning(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    warning: &ReadOnlyWorktreeWarning,
) -> Result<String> {
    let file_name = read_only_worktree_warning_file_name(warning.attempt);
    let path = store.write_step_auxiliary_json_artifact(step_id, &file_name, warning)?;
    metadata
        .step_mut(step_id)?
        .warnings
        .push(warning.summary.clone());
    metadata.ensure_step_auxiliary_artifact(
        step_id,
        file_name.clone(),
        path,
        StepAuxiliaryArtifactKind::Output,
    )?;
    store.write_runtime_metadata_preserving_user_fields(metadata)?;
    Ok(format!("warning: {}\n", warning.summary))
}

fn record_read_only_worktree_violation(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    warning: &ReadOnlyWorktreeWarning,
) -> Result<String> {
    let file_name = read_only_worktree_violation_file_name(warning.attempt);
    let path = store.write_step_auxiliary_json_artifact(step_id, &file_name, warning)?;
    metadata.ensure_step_auxiliary_artifact(
        step_id,
        file_name.clone(),
        path,
        StepAuxiliaryArtifactKind::Output,
    )?;
    store.write_runtime_metadata_preserving_user_fields(metadata)?;
    Ok(format!(
        "error: {}\nread-only mutation policy violation: step '{step_id}' is read-only and allow_read_only_mutations is false. Restoring the workflow worktree to its pre-step baseline and stopping the task.\n",
        warning.summary
    ))
}

fn read_only_worktree_warning_file_name(attempt: u32) -> String {
    format!("{READONLY_WORKTREE_WARNING_FILE_PREFIX}-{attempt:02}.json")
}

fn read_only_worktree_violation_file_name(attempt: u32) -> String {
    format!("{READONLY_WORKTREE_VIOLATION_FILE_PREFIX}-{attempt:02}.json")
}

fn read_only_violation_restore_text(guard: &ReadOnlyWorktreeGuard) -> String {
    match guard.restore_baseline() {
        Ok(()) => "read-only mutation policy: restored workflow worktree to pre-step baseline.\n"
            .to_owned(),
        Err(error) => {
            format!("error: failed to restore workflow worktree to pre-step baseline: {error:#}\n")
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_harness_read_only_warning(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    control: &TaskControl,
    step_id: &str,
    attempt: u32,
    warning: &ReadOnlyWorktreeWarning,
    stream_capture: &TranscriptStreamCapture,
) -> Result<()> {
    let text = record_read_only_worktree_warning(store, metadata, step_id, warning)?;
    append_harness_read_only_warning_stream(
        store,
        control,
        step_id,
        attempt,
        stream_capture,
        &text,
    )?;
    store.append_stdout_log(step_id, &text)
}

#[allow(clippy::too_many_arguments)]
fn apply_harness_read_only_violation(
    guard: &ReadOnlyWorktreeGuard,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    control: &TaskControl,
    step_id: &str,
    attempt: u32,
    warning: &ReadOnlyWorktreeWarning,
    stream_capture: &TranscriptStreamCapture,
) -> Result<StepDisposition> {
    let text = record_read_only_worktree_violation(store, metadata, step_id, warning)?;
    append_harness_read_only_violation_stream(
        store,
        control,
        step_id,
        attempt,
        stream_capture,
        &text,
    )?;
    store.append_stderr_log(step_id, &text)?;
    let restore_text = read_only_violation_restore_text(guard);
    append_harness_read_only_violation_stream(
        store,
        control,
        step_id,
        attempt,
        stream_capture,
        &restore_text,
    )?;
    store.append_stderr_log(step_id, &restore_text)?;
    fail_step(
        store,
        metadata,
        step_id,
        format!("{}\n{}", text.trim_end(), restore_text.trim_end()),
    )?;
    Ok(StepDisposition::Stopped)
}

#[allow(clippy::too_many_arguments)]
fn handle_harness_read_only_guard(
    guard: &Option<ReadOnlyWorktreeGuard>,
    step: &Step,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    control: &TaskControl,
    attempt: u32,
    label: &str,
    stream_capture: &TranscriptStreamCapture,
) -> Result<Option<StepDisposition>> {
    let Some(guard) = guard else {
        return Ok(None);
    };
    let Some(warning) = guard.detect_warning(label, &step.id, attempt)? else {
        return Ok(None);
    };
    if step.allow_read_only_mutations {
        apply_harness_read_only_warning(
            store,
            metadata,
            control,
            &step.id,
            attempt,
            &warning,
            stream_capture,
        )?;
        return Ok(None);
    }

    apply_harness_read_only_violation(
        guard,
        store,
        metadata,
        control,
        &step.id,
        attempt,
        &warning,
        stream_capture,
    )
    .map(Some)
}

fn handle_workflow_read_only_guard(
    guard: &Option<ReadOnlyWorktreeGuard>,
    step: &Step,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    control: &TaskControl,
    attempt: u32,
    label: &str,
) -> Result<Option<StepDisposition>> {
    let Some(guard) = guard else {
        return Ok(None);
    };
    let Some(warning) = guard.detect_warning(label, &step.id, attempt)? else {
        return Ok(None);
    };
    if step.allow_read_only_mutations {
        let text = record_read_only_worktree_warning(store, metadata, &step.id, &warning)?;
        append_workflow_read_only_warning_stream(
            store, metadata, control, &step.id, attempt, &text,
        )?;
        store.append_stdout_log(&step.id, &text)?;
        return Ok(None);
    }

    let text = record_read_only_worktree_violation(store, metadata, &step.id, &warning)?;
    append_workflow_read_only_violation_stream(store, metadata, control, &step.id, attempt, &text)?;
    store.append_stderr_log(&step.id, &text)?;
    let restore_text = read_only_violation_restore_text(guard);
    append_workflow_read_only_violation_stream(
        store,
        metadata,
        control,
        &step.id,
        attempt,
        &restore_text,
    )?;
    store.append_stderr_log(&step.id, &restore_text)?;
    fail_step(
        store,
        metadata,
        &step.id,
        format!("{}\n{}", text.trim_end(), restore_text.trim_end()),
    )?;
    Ok(Some(StepDisposition::Stopped))
}

fn append_harness_read_only_warning_stream(
    store: &ArtifactStore,
    control: &TaskControl,
    step_id: &str,
    attempt: u32,
    stream_capture: &TranscriptStreamCapture,
    text: &str,
) -> Result<()> {
    append_attempt_transcript_stream_text(
        store,
        step_id,
        attempt,
        stream_capture,
        TranscriptStreamKind::Stdout,
        text,
    )?;
    forward_read_only_warning_stream(control, step_id, text);
    Ok(())
}

fn append_harness_read_only_violation_stream(
    store: &ArtifactStore,
    control: &TaskControl,
    step_id: &str,
    attempt: u32,
    stream_capture: &TranscriptStreamCapture,
    text: &str,
) -> Result<()> {
    append_attempt_transcript_stream_text(
        store,
        step_id,
        attempt,
        stream_capture,
        TranscriptStreamKind::Stderr,
        text,
    )?;
    forward_read_only_violation_stream(control, step_id, text);
    Ok(())
}

fn append_workflow_read_only_warning_stream(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    control: &TaskControl,
    step_id: &str,
    attempt: u32,
    text: &str,
) -> Result<()> {
    ensure_step_attempt_transcript_artifact(store, metadata, step_id, attempt)?;
    store.append_attempt_transcript_event(
        step_id,
        attempt,
        &TranscriptEvent::tool_output(
            Some("workflow/stdout".to_owned()),
            Some("workflow".to_owned()),
            text.to_owned(),
        ),
    )?;
    forward_read_only_warning_stream(control, step_id, text);
    Ok(())
}

fn append_workflow_read_only_violation_stream(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    control: &TaskControl,
    step_id: &str,
    attempt: u32,
    text: &str,
) -> Result<()> {
    ensure_step_attempt_transcript_artifact(store, metadata, step_id, attempt)?;
    store.append_attempt_transcript_event(
        step_id,
        attempt,
        &TranscriptEvent::tool_output(
            Some("workflow/stderr".to_owned()),
            Some("workflow".to_owned()),
            text.to_owned(),
        ),
    )?;
    forward_read_only_violation_stream(control, step_id, text);
    Ok(())
}

fn forward_read_only_warning_stream(control: &TaskControl, step_id: &str, text: &str) {
    forward_harness_event(
        control,
        HarnessStreamEvent::Stdout {
            step_id: step_id.to_owned(),
            chunk: text.to_owned(),
        },
    );
}

fn forward_read_only_violation_stream(control: &TaskControl, step_id: &str, text: &str) {
    forward_harness_event(
        control,
        HarnessStreamEvent::Stderr {
            step_id: step_id.to_owned(),
            chunk: text.to_owned(),
        },
    );
}

fn append_response_logs_if_missing(
    store: &ArtifactStore,
    step_id: &str,
    response: &HarnessResponse,
) -> Result<()> {
    let (stdout_tail, stderr_tail) = store.read_log_tails(step_id)?;
    if response_log_missing(&stdout_tail, &response.stdout) {
        store.append_stdout_log(step_id, &response.stdout)?;
    }
    if response_log_missing(&stderr_tail, &response.stderr) {
        store.append_stderr_log(step_id, &response.stderr)?;
    }
    Ok(())
}

fn response_log_missing(log_tail: &str, response_tail: &str) -> bool {
    let response_tail = response_tail.trim_end();
    !response_tail.is_empty() && !log_tail.contains(response_tail)
}

fn transcript_stdout_for_response(stdout: &str, response: &HarnessResponse) -> String {
    let output = response.output.as_ref();
    transcript_stdout_for_harness_response(
        stdout,
        output.and_then(HarnessOutput::json),
        output.and_then(HarnessOutput::markdown),
    )
}

fn transcript_stdout_for_stream(stdout: &str, response: &HarnessResponse) -> String {
    transcript_stdout_for_harness_response(
        stdout,
        response.output.as_ref().and_then(HarnessOutput::json),
        None,
    )
}

fn write_completed_artifact(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    output: &HarnessOutput,
) -> Result<()> {
    let artifact = match (step.artifact_format, output) {
        (StepArtifactFormat::Json, HarnessOutput::Json(value)) => {
            store.write_artifact(&step.id, value, &step.output_schema)?
        }
        (StepArtifactFormat::Markdown, HarnessOutput::Markdown(markdown)) => {
            store.write_markdown_artifact(&step.id, markdown)?
        }
        (StepArtifactFormat::Json, HarnessOutput::Markdown(_)) => {
            bail!("JSON step '{}' produced markdown output", step.id)
        }
        (StepArtifactFormat::Markdown, HarnessOutput::Json(_)) => {
            bail!("markdown step '{}' produced JSON output", step.id)
        }
    };
    metadata.update_step(&step.id, |step_meta| {
        step_meta.mark_completed(artifact);
    })?;
    update_completed_step_task_title(metadata, step, output);
    Ok(())
}

fn write_completed_json_artifact(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
    value: &Value,
) -> Result<()> {
    write_completed_artifact(store, metadata, step, &HarnessOutput::Json(value.clone()))
}

fn update_completed_step_task_title(
    metadata: &mut TaskMetadata,
    step: &Step,
    output: &HarnessOutput,
) {
    let title = match output {
        HarnessOutput::Markdown(markdown)
            if step.checkpoint_kind() == Some(StepCheckpointKind::WorkflowPlan) =>
        {
            plan_title_from_markdown(markdown)
        }
        HarnessOutput::Json(value) if step.harness_role == Some(HarnessRole::Git) => {
            serde_json::from_value::<CommitMessage>(value.clone())
                .ok()
                .and_then(|message| first_compact_title([Some(message.subject.as_str())]))
        }
        _ => None,
    };

    if let Some(title) = title {
        metadata.title = title;
        metadata.touch();
    }
}

// The workspace can read the exact persisted prefix. Other consumers
// still receive the original event stream.
fn send_transcript_boundary(control: &TaskControl, step_id: &str, boundary: u64) -> bool {
    if control.tui_owned
        && let Some(sender) = &control.event_sender
    {
        let _ = sender.send(TaskEvent::TranscriptAdvanced {
            step_id: step_id.to_owned(),
            boundary,
        });
        return true;
    }
    false
}

fn forward_harness_event(control: &TaskControl, event: HarnessStreamEvent) {
    if let Some(sender) = &control.event_sender {
        let _ = sender.send(TaskEvent::Harness(event));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchedHarnessStreamKind {
    Stdout,
    Stderr,
}

#[derive(Debug)]
struct PendingHarnessStream {
    kind: BatchedHarnessStreamKind,
    step_id: String,
    chunk: String,
    first_buffered_at: Instant,
}

#[derive(Debug)]
struct PendingSemanticTranscript {
    step_id: String,
    event: TranscriptEvent,
    first_buffered_at: Instant,
}

const USAGE_PERSIST_COALESCE_INTERVAL: Duration = Duration::from_millis(500);

struct PendingUsagePersist {
    parent_step_id: String,
    invocation_index: u32,
    usage: StepUsageMetrics,
    request_usage: Vec<crate::artifacts::RequestUsageRecord>,
    first_buffered_at: Instant,
}

#[derive(Default)]
struct HarnessStreamBatcher {
    pending_stream: Option<PendingHarnessStream>,
    pending_semantic: Option<PendingSemanticTranscript>,
    pending_usage: Option<PendingUsagePersist>,
    transcript_appender: Option<((String, u32), crate::artifacts::ActiveTranscriptAppender)>,
}

impl HarnessStreamBatcher {
    fn has_pending(&self) -> bool {
        self.pending_stream.is_some()
            || self.pending_semantic.is_some()
            || self.pending_usage.is_some()
    }

    fn flush_deadline(&self) -> Option<Instant> {
        [
            self.pending_stream
                .as_ref()
                .map(|pending| pending.first_buffered_at + HARNESS_STREAM_BATCH_WINDOW),
            self.pending_semantic
                .as_ref()
                .map(|pending| pending.first_buffered_at + HARNESS_STREAM_BATCH_WINDOW),
            self.pending_usage
                .as_ref()
                .map(|pending| pending.first_buffered_at + USAGE_PERSIST_COALESCE_INTERVAL),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn queue_usage(
        &mut self,
        parent_step_id: &str,
        invocation_index: u32,
        usage: StepUsageMetrics,
        request_usage: Vec<crate::artifacts::RequestUsageRecord>,
    ) {
        if usage.is_empty() && request_usage.is_empty() {
            return;
        }
        let first_buffered_at = self
            .pending_usage
            .as_ref()
            .filter(|pending| {
                pending.parent_step_id == parent_step_id
                    && pending.invocation_index == invocation_index
            })
            .map_or_else(Instant::now, |pending| pending.first_buffered_at);
        self.pending_usage = Some(PendingUsagePersist {
            parent_step_id: parent_step_id.to_owned(),
            invocation_index,
            usage,
            request_usage,
            first_buffered_at,
        });
    }

    fn clear_pending_usage(&mut self) {
        self.pending_usage = None;
    }

    fn flush_due_usage(
        &mut self,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
    ) -> Result<()> {
        if self.pending_usage.as_ref().is_some_and(|pending| {
            pending.first_buffered_at + USAGE_PERSIST_COALESCE_INTERVAL <= Instant::now()
        }) {
            self.flush_pending_usage(store, metadata)?;
        }
        Ok(())
    }

    fn flush_pending_usage(
        &mut self,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
    ) -> Result<()> {
        let Some(pending) = self.pending_usage.take() else {
            return Ok(());
        };
        update_harness_invocation_audit_usage(
            store,
            metadata,
            &pending.parent_step_id,
            pending.invocation_index,
            pending.usage,
            pending.request_usage,
        )
    }

    fn append_transcript_events(
        &mut self,
        store: &ArtifactStore,
        step_id: &str,
        attempt: u32,
        events: impl IntoIterator<Item = impl std::borrow::Borrow<TranscriptEvent>>,
    ) -> Result<u64> {
        let needs_open =
            self.transcript_appender
                .as_ref()
                .is_none_or(|((cached_step, cached_attempt), _)| {
                    cached_step != step_id || *cached_attempt != attempt
                });
        if needs_open {
            self.transcript_appender = None;
            let appender = store.open_attempt_transcript_appender(step_id, attempt)?;
            self.transcript_appender = Some(((step_id.to_owned(), attempt), appender));
        }
        self.transcript_appender
            .as_mut()
            .expect("transcript appender initialized")
            .1
            .append_events(events)
    }

    fn close_transcript_appender(&mut self) {
        self.transcript_appender = None;
    }

    fn push_stream(
        &mut self,
        kind: BatchedHarnessStreamKind,
        step_id: String,
        chunk: String,
    ) -> Vec<HarnessStreamEvent> {
        if chunk.is_empty() {
            return Vec::new();
        }
        let now = Instant::now();
        let mut flushed = Vec::new();
        let should_switch = self.pending_stream.as_ref().is_some_and(|pending| {
            pending.kind != kind || pending.step_id.as_str() != step_id.as_str()
        });
        if should_switch {
            self.flush_into(&mut flushed);
        }
        if self.pending_stream.is_none() {
            self.pending_stream = Some(PendingHarnessStream {
                kind,
                step_id,
                chunk: String::new(),
                first_buffered_at: now,
            });
        }
        if let Some(pending) = &mut self.pending_stream {
            pending.chunk.push_str(&chunk);
            if pending.chunk.len() >= HARNESS_STREAM_BATCH_BYTE_CAP {
                self.flush_into(&mut flushed);
            }
        }
        flushed
    }

    #[cfg(test)]
    fn push(
        &mut self,
        kind: BatchedHarnessStreamKind,
        step_id: String,
        chunk: String,
    ) -> Vec<HarnessStreamEvent> {
        self.push_stream(kind, step_id, chunk)
    }

    fn push_semantic(
        &mut self,
        step_id: String,
        event: TranscriptEvent,
    ) -> Vec<HarnessStreamEvent> {
        let mut flushed = Vec::new();
        if event.body().is_empty()
            && event.kind() != crate::artifacts::TranscriptEventKind::ToolCall
            && !event.has_command_metadata()
        {
            return flushed;
        }
        let now = Instant::now();
        if let Some(pending) = &mut self.pending_semantic
            && pending.step_id == step_id
            && pending.event.coalesces_with(&event)
            && !matches!(&event, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == "acp/tool")
        {
            pending.event.push_body(event.body());
            if pending.event.body().len() >= HARNESS_STREAM_BATCH_BYTE_CAP {
                self.flush_into(&mut flushed);
            }
            return flushed;
        }
        self.flush_into(&mut flushed);
        self.pending_semantic = Some(PendingSemanticTranscript {
            step_id,
            event,
            first_buffered_at: now,
        });
        flushed
    }

    fn flush_due(&mut self) -> Vec<HarnessStreamEvent> {
        let mut flushed = Vec::new();
        let now = Instant::now();
        if self
            .pending_semantic
            .as_ref()
            .is_some_and(|pending| pending.first_buffered_at + HARNESS_STREAM_BATCH_WINDOW <= now)
        {
            self.flush_semantic_into(&mut flushed);
        }
        if self
            .pending_stream
            .as_ref()
            .is_some_and(|pending| pending.first_buffered_at + HARNESS_STREAM_BATCH_WINDOW <= now)
        {
            self.flush_stream_into(&mut flushed);
        }
        flushed
    }

    fn flush(&mut self) -> Vec<HarnessStreamEvent> {
        let mut flushed = Vec::new();
        self.flush_into(&mut flushed);
        flushed
    }

    fn flush_into(&mut self, flushed: &mut Vec<HarnessStreamEvent>) {
        self.flush_semantic_into(flushed);
        self.flush_stream_into(flushed);
    }

    fn flush_stream_into(&mut self, flushed: &mut Vec<HarnessStreamEvent>) {
        let Some(pending) = self.pending_stream.take() else {
            return;
        };
        let event = match pending.kind {
            BatchedHarnessStreamKind::Stdout => HarnessStreamEvent::Stdout {
                step_id: pending.step_id,
                chunk: pending.chunk,
            },
            BatchedHarnessStreamKind::Stderr => HarnessStreamEvent::Stderr {
                step_id: pending.step_id,
                chunk: pending.chunk,
            },
        };
        flushed.push(event);
    }

    fn flush_semantic_into(&mut self, flushed: &mut Vec<HarnessStreamEvent>) {
        let Some(pending) = self.pending_semantic.take() else {
            return;
        };
        flushed.push(HarnessStreamEvent::SemanticTranscript {
            step_id: pending.step_id,
            event: pending.event,
        });
    }
}

fn record_and_forward_batched_harness_events(
    store: &ArtifactStore,
    control: &TaskControl,
    transcript_step_id: &str,
    attempt: u32,
    stream_capture: &mut TranscriptStreamCapture,
    event_batcher: &mut HarnessStreamBatcher,
    events: Vec<HarnessStreamEvent>,
) -> Result<()> {
    for event in events {
        match &event {
            HarnessStreamEvent::SemanticTranscript { event, .. } => {
                if !control.tui_owned
                    && let TranscriptEvent::ToolOutput {
                        method: Some(method),
                        body,
                        ..
                    } = event
                    && method == "approval"
                {
                    eprintln!("{body}");
                }
                stream_capture.mark_semantic_seen();
                let boundary = event_batcher.append_transcript_events(
                    store,
                    transcript_step_id,
                    attempt,
                    [event],
                )?;
                if send_transcript_boundary(control, transcript_step_id, boundary) {
                    continue;
                }
            }
            HarnessStreamEvent::Stdout { chunk, .. } => {
                stream_capture.push(TranscriptStreamKind::Stdout, chunk);
                if !stream_capture.has_semantic_stream() {
                    event_batcher.close_transcript_appender();
                    append_attempt_transcript_stream_text(
                        store,
                        transcript_step_id,
                        attempt,
                        stream_capture,
                        TranscriptStreamKind::Stdout,
                        chunk,
                    )?;
                }
            }
            HarnessStreamEvent::Stderr { chunk, .. } => {
                stream_capture.push(TranscriptStreamKind::Stderr, chunk);
                if !stream_capture.has_semantic_stream() {
                    event_batcher.close_transcript_appender();
                    append_attempt_transcript_stream_text(
                        store,
                        transcript_step_id,
                        attempt,
                        stream_capture,
                        TranscriptStreamKind::Stderr,
                        chunk,
                    )?;
                }
            }
            HarnessStreamEvent::Progress { .. }
            | HarnessStreamEvent::UserQuestion { .. }
            | HarnessStreamEvent::AutoAnsweredQuestion { .. }
            | HarnessStreamEvent::RateLimit { .. }
            | HarnessStreamEvent::Selection { .. }
            | HarnessStreamEvent::Usage { .. } => {}
        }
        forward_harness_event(control, event);
    }
    Ok(())
}

fn flush_harness_event_batcher(
    store: &ArtifactStore,
    control: &TaskControl,
    transcript_step_id: &str,
    attempt: u32,
    stream_capture: &mut TranscriptStreamCapture,
    event_batcher: &mut HarnessStreamBatcher,
) -> Result<()> {
    let events = event_batcher.flush();
    record_and_forward_batched_harness_events(
        store,
        control,
        transcript_step_id,
        attempt,
        stream_capture,
        event_batcher,
        events,
    )?;
    event_batcher.close_transcript_appender();
    Ok(())
}

fn flush_due_harness_event_batcher(
    store: &ArtifactStore,
    control: &TaskControl,
    transcript_step_id: &str,
    attempt: u32,
    stream_capture: &mut TranscriptStreamCapture,
    event_batcher: &mut HarnessStreamBatcher,
) -> Result<()> {
    let events = event_batcher.flush_due();
    record_and_forward_batched_harness_events(
        store,
        control,
        transcript_step_id,
        attempt,
        stream_capture,
        event_batcher,
        events,
    )
}

#[allow(clippy::too_many_arguments)]
fn record_and_forward_harness_event(
    store: &ArtifactStore,
    control: &TaskControl,
    transcript_step_id: &str,
    attempt: u32,
    event: HarnessStreamEvent,
    stream_capture: &mut TranscriptStreamCapture,
    stream_formatter: &mut CodexJsonlDisplayFormatter,
    event_batcher: &mut HarnessStreamBatcher,
) -> Result<()> {
    match event {
        HarnessStreamEvent::SemanticTranscript { step_id, event } => {
            let events = event_batcher.push_semantic(step_id, event);
            record_and_forward_batched_harness_events(
                store,
                control,
                transcript_step_id,
                attempt,
                stream_capture,
                event_batcher,
                events,
            )?;
        }
        HarnessStreamEvent::Stdout { step_id, chunk } => {
            let chunk = stream_formatter.format_chunk(&chunk);
            if !chunk.is_empty() {
                let events =
                    event_batcher.push_stream(BatchedHarnessStreamKind::Stdout, step_id, chunk);
                record_and_forward_batched_harness_events(
                    store,
                    control,
                    transcript_step_id,
                    attempt,
                    stream_capture,
                    event_batcher,
                    events,
                )?;
            }
        }
        HarnessStreamEvent::Stderr { step_id, chunk } => {
            let events =
                event_batcher.push_stream(BatchedHarnessStreamKind::Stderr, step_id, chunk);
            record_and_forward_batched_harness_events(
                store,
                control,
                transcript_step_id,
                attempt,
                stream_capture,
                event_batcher,
                events,
            )?;
        }
        progress @ HarnessStreamEvent::Progress { .. } => forward_harness_event(control, progress),
        immediate @ (HarnessStreamEvent::UserQuestion { .. }
        | HarnessStreamEvent::AutoAnsweredQuestion { .. }
        | HarnessStreamEvent::RateLimit { .. }) => {
            flush_harness_event_formatter(
                store,
                control,
                transcript_step_id,
                attempt,
                stream_capture,
                stream_formatter,
                event_batcher,
            )?;
            flush_harness_event_batcher(
                store,
                control,
                transcript_step_id,
                attempt,
                stream_capture,
                event_batcher,
            )?;
            forward_harness_event(control, immediate);
        }
        HarnessStreamEvent::Selection { .. } | HarnessStreamEvent::Usage { .. } => {}
    }
    Ok(())
}

fn flush_harness_event_formatter(
    store: &ArtifactStore,
    control: &TaskControl,
    transcript_step_id: &str,
    attempt: u32,
    stream_capture: &mut TranscriptStreamCapture,
    stream_formatter: &mut CodexJsonlDisplayFormatter,
    event_batcher: &mut HarnessStreamBatcher,
) -> Result<()> {
    let chunk = stream_formatter.finish();
    if chunk.is_empty() {
        return Ok(());
    }
    let events = event_batcher.push_stream(BatchedHarnessStreamKind::Stdout, String::new(), chunk);
    record_and_forward_batched_harness_events(
        store,
        control,
        transcript_step_id,
        attempt,
        stream_capture,
        event_batcher,
        events,
    )?;
    Ok(())
}

fn step_timeout_or_default(step: &Step) -> Duration {
    let timeout = step.timeout();
    if timeout.is_zero() {
        DEFAULT_TEST_TIMEOUT
    } else {
        timeout
    }
}

fn test_progress_recorder<'a>(
    store: &ArtifactStore,
    control: &'a TaskControl,
    step_id: &str,
    attempt: u32,
) -> Result<impl FnMut(TestCommandProgress) -> Result<()> + 'a> {
    let execution = store.acquire_execution_for_write(step_id, Some(attempt))?;
    let batch_id = Uuid::new_v4();
    Ok(move |progress| {
        let event = test_command_transcript_event(batch_id, progress);
        execution.append_complete_transcript_event(&event)?;
        if control.tui_owned
            && send_transcript_boundary(
                control,
                &execution.record().step_id,
                fs::metadata(execution.transcript_path())?.len(),
            )
        {
            return Ok(());
        }
        forward_harness_event(
            control,
            HarnessStreamEvent::SemanticTranscript {
                step_id: execution.record().step_id.clone(),
                event,
            },
        );
        Ok(())
    })
}

fn test_command_transcript_event(batch_id: Uuid, event: TestCommandProgress) -> TranscriptEvent {
    match event {
        TestCommandProgress::Started { index, command } => {
            let command_line = shell_words::join(&command);
            TranscriptEvent::tool_call(
                "forgra/test-command",
                Some("command".to_owned()),
                serde_json::json!({ "command": command }),
                String::new(),
            )
            .with_item_id(Some(format!("test:{batch_id}:{index}")))
            .with_command(Some(command_line))
            .with_status(Some("running".to_owned()))
        }
        TestCommandProgress::Finished { index, result } => {
            let status = if result.success {
                "completed".to_owned()
            } else if let Some(code) = result.status_code {
                format!("exit {code}")
            } else {
                "failed".to_owned()
            };
            let mut body = String::new();
            if !result.stdout.is_empty() {
                body.push_str(&result.stdout);
            }
            if !result.stderr.is_empty() {
                if !body.is_empty() && !body.ends_with('\n') {
                    body.push('\n');
                }
                body.push_str(&result.stderr);
            }
            TranscriptEvent::tool_output(
                Some("forgra/test-command".to_owned()),
                Some("command".to_owned()),
                body,
            )
            .with_item_id(Some(format!("test:{batch_id}:{index}")))
            .with_command(Some(shell_words::join(&result.command)))
            .with_status(Some(status))
        }
        TestCommandProgress::Errored {
            index,
            command,
            error,
        } => TranscriptEvent::tool_output(
            Some("forgra/test-command".to_owned()),
            Some("command".to_owned()),
            error,
        )
        .with_item_id(Some(format!("test:{batch_id}:{index}")))
        .with_command(Some(shell_words::join(&command)))
        .with_status(Some("failed".to_owned())),
    }
}

fn gate_artifact_passed(
    minimum: ReviewMinimum,
    source: Option<&Step>,
    value: Value,
) -> Result<bool> {
    if let Some(step) = source
        && matches!(step.output_type_title(), Some("ReviewResultV3"))
    {
        return Ok(!parse_review_artifact(step, value)?.is_blocking(minimum));
    }
    if value
        .get("verdict")
        .and_then(Value::as_str)
        .is_some_and(|verdict| verdict == "block")
    {
        return Ok(false);
    }
    if value
        .get("passed")
        .and_then(Value::as_bool)
        .is_some_and(|passed| !passed)
    {
        return Ok(false);
    }
    Ok(true)
}

fn finalize_result_artifact(
    store: &ArtifactStore,
    patch_artifact: &str,
    commit_intent_artifact: &str,
    tests_artifact: Option<&str>,
    summary_artifact: Option<&str>,
) -> Result<FinalWorkflowResult> {
    let patch_value = store.read_artifact(patch_artifact)?;
    let commit_value = store.read_artifact(commit_intent_artifact)?;
    let patch: CollectPatchResult = serde_json::from_value(patch_value)
        .with_context(|| format!("reading collect_patch artifact '{patch_artifact}'"))?;
    let commit_message: CommitMessage = serde_json::from_value(commit_value)
        .with_context(|| format!("reading commit intent artifact '{commit_intent_artifact}'"))?;
    let patch_artifact = patch
        .patch_artifact
        .clone()
        .ok_or_else(|| anyhow!("collect_patch artifact did not contain a patch"))?;
    let test_summary = match tests_artifact {
        Some(id) => {
            let tests: RunTestsResult = serde_json::from_value(store.read_artifact(id)?)
                .with_context(|| format!("reading run_tests artifact '{id}'"))?;
            tests.summary
        }
        None => "workflow tests were not configured".to_owned(),
    };
    let summary = match summary_artifact {
        Some(id) => artifact_summary(&store.read_artifact(id)?),
        None => None,
    }
    .unwrap_or_else(|| "workflow completed with changes".to_owned());

    validate_commit_message(&commit_message)?;
    Ok(FinalWorkflowResult {
        changed_files: patch.changed_files,
        patch_artifact,
        commit_message,
        summary,
        test_summary,
    })
}

fn artifact_summary(value: &Value) -> Option<String> {
    value
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|summary| !summary.is_empty())
        .map(str::to_owned)
}

fn validate_commit_message(message: &CommitMessage) -> Result<()> {
    crate::workflows::types::validate_commit_message_contract(message).map_err(anyhow::Error::msg)
}

fn require_saved_step(metadata: &TaskMetadata, step_id: &str) -> Result<()> {
    if metadata
        .runtime_graph()
        .as_ref()
        .and_then(|graph| graph.step(step_id))
        .is_none()
    {
        bail!("workflow graph does not contain step '{step_id}'");
    }
    if metadata.step(step_id).is_none() {
        bail!("task metadata does not contain step '{step_id}'");
    }
    Ok(())
}

pub fn answer_user_step(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    answer: Value,
) -> Result<TaskOutcome> {
    answer_user_step_if_current(base, task_id, step_id, None, answer)?
        .context("no current question")
}

/// A stale dialog is a normal race with another client. Check the numbered
/// path under the same lock that serializes recording and promoting answers.
pub(crate) fn answer_user_step_if_current(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    expected_question: Option<&str>,
    answer: Value,
) -> Result<Option<TaskOutcome>> {
    let store = ArtifactStore::find_from(base, task_id)?;
    let _lock = store.acquire_execution_lock()?;
    let mut metadata = store.read_metadata()?;
    let action = metadata.action_id(step_id)?;
    let step_id = action.as_str();
    if expected_question.is_some()
        && metadata
            .step(step_id)
            .and_then(|step| step.pending_question.as_deref())
            != expected_question
    {
        return Ok(None);
    }
    require_saved_step(&metadata, step_id)?;
    reconcile_question_for_step(&store, &mut metadata, Some(step_id))?;
    if metadata.status != TaskStatus::WaitingForUser {
        bail!(
            "task '{task_id}' is not waiting for user input; current status is {:?}",
            metadata.status
        );
    }
    let graph = metadata
        .runtime_graph()
        .ok_or_else(|| anyhow!("task metadata does not contain a workflow graph snapshot"))?;
    let step = graph
        .step(step_id)
        .ok_or_else(|| anyhow!("workflow graph does not contain step '{step_id}'"))?;
    let step_meta = metadata
        .step(step_id)
        .ok_or_else(|| anyhow!("task metadata does not contain step '{step_id}'"))?;
    if step_meta.status != StepStatus::WaitingForUser {
        bail!(
            "step '{step_id}' is not waiting for user input; current status is {:?}",
            step_meta.status
        );
    }
    let mut queued = read_queued_user_question(&store, step_id)?;
    if matches!(step_id, "plan" | "replan") && metadata.has_replan() {
        anyhow::ensure!(
            matches!(queued.presentation, UserQuestionPresentation::Question),
            "Use a checkpoint decision to answer this planning step"
        );
    }
    anyhow::ensure!(
        !conflict_scope::pending(&metadata, step_id)
            && !matches!(
                queued.presentation,
                UserQuestionPresentation::ConflictScopeApproval { .. }
            ),
        "use the extra changes checkpoint to approve, retry or stop the resolution"
    );
    if queued
        .question_kind
        .is_some_and(HarnessQuestionKind::is_muse)
    {
        crate::muse::Recovery::answer(
            &crate::muse::Recovery::path(
                &store,
                queued.resolver_invocation.as_deref().unwrap_or(step_id),
            ),
            &queued.question,
            &answer,
        )?;
    }
    let answer = if queued
        .question_kind
        .is_some_and(HarnessQuestionKind::is_muse)
    {
        Value::String("Muse decision recorded".into())
    } else {
        answer
    };
    let answer = crate::harness_adapters::AcpRecovery::validate_step_answer(
        &store,
        step_id,
        queued.question_kind,
        &queued.question,
        answer,
        |submitted| {
            let mut fallback = crate::user_questions::ExplainIdentity::new(false);
            fallback.secret = true;
            let id = queued.explain.as_deref().unwrap_or(&fallback);
            for event in id.rejected_form_events(&queued.question, submitted) {
                append_question_event(&store, None, step_id, step_meta.attempts, event)?;
            }
            Ok(())
        },
    )?;
    // Older queued harness questions already carry their kind, including resolver questions.
    let harness_question = matches!(queued.presentation, UserQuestionPresentation::Question)
        && (queued.resolver_invocation.is_some() || queued.question_kind.is_some());
    match step.kind {
        StepKind::AskUser { .. } if !harness_question => {
            write_completed_json_artifact(&store, &mut metadata, step, &answer)?;
        }
        _ => {
            anyhow::ensure!(
                harness_question
                    || matches!(step.kind, StepKind::Harness)
                    || (matches!(
                        step.kind,
                        StepKind::Tool {
                            tool: ToolSpec::Git { .. }
                        }
                    ) && matches!(queued.presentation, UserQuestionPresentation::Question)),
                "step '{step_id}' is not waiting for a harness answer"
            );
            let question = queued.question.clone();
            let attempt = metadata
                .step(&step.id)
                .map(|step_meta| step_meta.attempts)
                .unwrap_or(0);
            let control = queued.output_schema["title"] == "ReviewEffortControl"
                && queued.question_kind.is_none();
            let kind = match queued.question_kind {
                _ if control => StepUserAnswerKind::ReviewEffort,
                Some(
                    HarnessQuestionKind::MusePermission
                    | HarnessQuestionKind::MuseInput { .. }
                    | HarnessQuestionKind::AcpPermission,
                ) => StepUserAnswerKind::TerminalControl,
                // Replay full form answers only after matching the elicitation identity.
                Some(
                    HarnessQuestionKind::AcpForm | HarnessQuestionKind::AcpFormQuestion { .. },
                ) if answer["action"].is_string() => StepUserAnswerKind::TerminalControl,
                _ if queued.resolver_invocation.is_some() => {
                    StepUserAnswerKind::ResolverClarification
                }
                _ => StepUserAnswerKind::Clarification,
            };
            if control {
                let value = answer
                    .as_str()
                    .or_else(|| answer["answer"].as_str())
                    .context("select a review effort")?;
                anyhow::ensure!(
                    queued.options.iter().any(|o| o.label == value),
                    "unsupported review effort"
                );
                store.append_step_user_answer_with_kind(
                    &step.id,
                    &question,
                    Value::String(value.into()),
                    kind,
                )?;
            } else {
                store.append_step_user_answer_with_kind(
                    &step.id,
                    &question,
                    answer.clone(),
                    kind,
                )?;
                if let Some(id) = queued.explain.as_deref().filter(|id| !id.fields.is_empty()) {
                    for event in id.form_events(Some(&answer)) {
                        append_question_event(&store, None, &step.id, attempt, event)?;
                    }
                } else if let Some(id) = queued.explain.as_deref() {
                    append_question_event(
                        &store,
                        None,
                        &step.id,
                        attempt,
                        queued_answer_event(id, &queued, &answer),
                    )?;
                } else if queued.question_kind.is_some_and(|kind| {
                    kind.is_acp_question()
                        || matches!(
                            kind,
                            HarnessQuestionKind::AcpForm
                                | HarnessQuestionKind::CodexAppServerUserInput
                        )
                }) {
                    let mut id = crate::user_questions::ExplainIdentity::new(false);
                    id.secret = true;
                    append_question_event(
                        &store,
                        None,
                        &step.id,
                        attempt,
                        crate::user_questions::exchange(&id, &question, Some("[REDACTED]"), false),
                    )?;
                } else {
                    append_queued_harness_answer_transcript(
                        &store,
                        &step.id,
                        attempt,
                        &answer,
                        &queued.options,
                    )?;
                }
            }
            let auto_enabled = metadata
                .runtime_options
                .as_ref()
                .is_some_and(|options| options.question_auto_answer.auto_answers_recommended());
            let mut pending_next = queued.remaining.pop_front();
            while let Some(next) = pending_next.take() {
                if auto_enabled && let Some(selection) = queue_auto_answer_selection(&next) {
                    let answer = selection.to_live_answer(None);
                    record_auto_answered_question(
                        &store,
                        &step.id,
                        queued.resolver_invocation.is_some(),
                        None,
                        &step.id,
                        attempt,
                        &next,
                        &answer,
                    )?;
                    pending_next = queued.remaining.pop_front();
                    continue;
                }
                if let Some(id) = next.explain.as_deref() {
                    append_question_event(
                        &store,
                        None,
                        &step.id,
                        attempt,
                        crate::user_questions::exchange(id, &next.question, None, false),
                    )?;
                }
                queued.question = next.question;
                queued.options = next.options;
                queued.explain = next.explain;
                queued.question_kind = Some(next.kind);
                queued.restored_indices = next.restored_indices;
                persist_user_question(&store, &mut metadata, step, queued)?;
                return Ok(Some(TaskOutcome::from_store(&store, &metadata)));
            }
            metadata.update_step(&step.id, |step_meta| {
                step_meta.status = StepStatus::Running;
                step_meta.error = None;
                step_meta.completed_at = None;
                step_meta.pending_question = None;
            })?;
            store.remove_question(step_id)?;
        }
    }
    store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
    Ok(Some(TaskOutcome::from_store(&store, &metadata)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DisplayedConflictReview {
    pub review: crate::artifacts::ConflictReview,
    pub verified: bool,
}

pub(crate) enum CheckpointSource {
    Command,
    Dashboard(
        Option<DisplayedConflictReview>,
        Option<StepAutomationMode>,
        Option<String>,
    ),
}

impl CheckpointSource {
    fn validate(&self, metadata: &TaskMetadata, step: &str, accepting: bool) -> Result<()> {
        if let Self::Dashboard(displayed, _, question) = self {
            if matches!(step, "plan" | "replan") {
                anyhow::ensure!(
                    metadata
                        .step(step)
                        .is_some_and(|s| s.pending_question == *question),
                    "Planning question changed. Reopen the approval."
                );
            }
            let current = metadata
                .step(step)
                .and_then(|s| s.retry_state.conflict_review);
            anyhow::ensure!(
                displayed.map(|d| d.review) == current
                    && (!accepting || displayed.is_none_or(|d| d.verified)),
                "The proposal changed or could not be verified. Reopen the review before answering."
            );
        }
        Ok(())
    }
}

pub fn accept_plan_approval(base: &Utf8Path, task_id: Uuid, step_id: &str) -> Result<TaskOutcome> {
    accept_checkpoint(base, task_id, step_id, CheckpointSource::Command)
}

pub(crate) fn accept_checkpoint(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    source: CheckpointSource,
) -> Result<TaskOutcome> {
    accept_with_models(base, task_id, step_id, source, None)
}

fn checkpoint_worktree(
    base: &Utf8Path,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
) -> Result<Utf8PathBuf> {
    let repo = prepare_target(&metadata.target)?;
    if metadata.worktree_recovery.is_some() {
        let settings = load_graph_execution_settings(&repo.root, base)?;
        let status = metadata.status;
        let path = blocked_worktree::acquire(store, metadata, &repo, &settings.worktrees)?;
        store.set_task_status(metadata, status)?;
        Ok(path)
    } else {
        let path = single_retained_worktree(metadata)
            .context("Missing worktree. Retry Implement or Stop.")?;
        retained_worktree_owner(metadata, &repo, &path)?;
        Ok(path)
    }
}

pub(crate) fn accept_with_models(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    source: CheckpointSource,
    changes: Option<plan_models::Submission<'_>>,
) -> Result<TaskOutcome> {
    let _lock = ArtifactStore::find_from(base, task_id)?.acquire_execution_lock()?;
    let (store, mut metadata, graph, approval, _state) =
        load_waiting_approval_step(base, task_id, step_id)?;
    let action = metadata.action_id(step_id)?;
    let step_id = action.as_str();
    source.validate(&metadata, step_id, true)?;
    if matches!(&approval, WaitingCheckpointStep::Failure { step } if is_git_tool_step(&graph, &step.id))
    {
        bail!(
            "Git failed. Retry the step with --reject or stop with --dismiss. Git cannot be skipped."
        );
    }
    if matches!(&approval, WaitingCheckpointStep::Failure { step } if is_workflow_plan_checkpoint_step(&graph, &step.id))
    {
        bail!(
            "Plan failed. Retry the step with --reject or stop with --dismiss. A failed Plan cannot be skipped."
        );
    }
    let planning = matches!(approval, WaitingCheckpointStep::Plan { .. })
        && matches!(step_id, "plan" | "replan");
    anyhow::ensure!(planning || changes.is_none(), "Expected Plan approval");
    let no_change = metadata.pending_no_change_approval(step_id).is_some();
    if no_change {
        let path = checkpoint_worktree(base, &store, &mut metadata)?;
        verify_no_change(&metadata, &path)?;
        if plan_subtasks::removes_baseline(&metadata, step_id) {
            plan_subtasks::effective_patch(&store, &metadata, step_id)?;
        }
        finish_no_change(&mut metadata, step_id)?;
    }
    match approval {
        WaitingCheckpointStep::Plan { step } if planning => {
            let original = if step_id == "replan" {
                validate_replan_execution(&metadata)?;
                Some(planning_markdown(&store, &metadata, "plan")?)
            } else {
                None
            };
            let markdown = planning_markdown(&store, &metadata, step_id)?;
            if let Some(displayed) = changes {
                let plan = metadata
                    .latest_step_execution("plan")
                    .context("Missing Plan")?;
                let revision = original
                    .as_deref()
                    .zip(metadata.latest_step_execution("replan"))
                    .map(|(text, execution)| (execution.sequence, text));
                anyhow::ensure!(
                    displayed.sequence == plan.sequence
                        && displayed.markdown == markdown
                        && displayed.revision == revision,
                    "Planning execution changed. Reopen the approval."
                );
            } else {
                anyhow::ensure!(
                    matches!(source, CheckpointSource::Command),
                    "Reopen the planning approval"
                );
            }
            let current = metadata.step_mut(step_id)?;
            current.mark_completed(current.artifact.clone().context("Missing Plan artifact")?);
            update_completed_step_task_title(
                &mut metadata,
                &step,
                &HarnessOutput::Markdown(markdown),
            );
            if step_id == "plan" {
                difficulty::schedule_replan(&mut metadata, true)?;
            }
        }
        WaitingCheckpointStep::Plan { step }
        | WaitingCheckpointStep::Tests { step, .. }
        | WaitingCheckpointStep::Generic { step } => {
            if metadata.in_plan_group() && step.id == "tests" {
                let tests: RunTestsResult = serde_json::from_value(store.read_artifact(&step.id)?)?;
                anyhow::ensure!(tests.passed, GROUP_TESTS_FAILED);
            }
            complete_existing_step_artifact(&store, &mut metadata, &step)?;
        }
        WaitingCheckpointStep::Review { step, .. } => {
            let review = parse_review_artifact(&step, store.read_artifact(&step.id)?)?;
            if review.is_blocking(review_minimum(&metadata)) {
                bail!(
                    "blocking review '{}' requires an explicit override confirmation",
                    step.id
                );
            }
            complete_existing_step_artifact(&store, &mut metadata, &step)?;
        }
        WaitingCheckpointStep::Failure { step } => {
            anyhow::ensure!(
                !metadata.in_plan_group() || matches!(step.id.as_str(), "refactor" | "replan"),
                "Retry the failed core step"
            );
            if step.id == "refactor" {
                refactor::restore(base, &store, &mut metadata)?;
            }
            metadata.update_step(&step.id, StepTaskMetadata::mark_skipped)?;
            if step.id == "replan" {
                validate_replan_execution(&metadata)?;
                planning_markdown(&store, &metadata, "plan")?;
                let plan = graph.step("plan").context("Missing Plan")?;
                let options = restore_task_options(&metadata);
                let mode = match source {
                    CheckpointSource::Dashboard(_, Some(live), _)
                        if options.automation()
                            == crate::workflows::types::TaskAutomationMode::Default =>
                    {
                        live
                    }
                    _ => options.resolved_step_automation(plan),
                };
                if mode == StepAutomationMode::Manual
                    && !metadata
                        .step_mut("replan")?
                        .retry_state
                        .original_plan_approved
                {
                    queue_checkpoint(
                        &store,
                        &mut metadata,
                        plan,
                        "",
                        checkpoint_presentation(plan),
                    )?;
                    return Ok(TaskOutcome::from_store(&store, &metadata));
                }
            }
        }
        WaitingCheckpointStep::ConflictScopeApproval { step } => {
            conflict_scope::decide(&store, &mut metadata, &step, None)?;
            return Ok(TaskOutcome::from_store(&store, &metadata));
        }
        WaitingCheckpointStep::GitConflictResolution { step } => {
            accept_git_conflict_resolution_checkpoint(&store, &mut metadata, &step)?;
        }
        WaitingCheckpointStep::GitConflictRecovery { .. } => {}
    }
    // A no-change approval clears the question and skips descendants in one durable write.
    if (planning || step_id == "replan")
        && (metadata.workflow_id == "plan_implement_review"
            || changes.is_some_and(|s| !s.changes.is_empty() || s.refactor.is_some()))
    {
        plan_models::finalize(&store.storage_base()?, &mut metadata, changes)?;
    }
    if no_change || matches!(step_id, "plan" | "replan") || step_id == "refactor" {
        store.publish_checkpoint_approval(&mut metadata, step_id)?;
    } else {
        store.remove_question(step_id)?;
        store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
    }
    Ok(TaskOutcome::from_store(&store, &metadata))
}

pub fn override_blocking_review_approval(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
) -> Result<TaskOutcome> {
    let _lock = ArtifactStore::find_from(base, task_id)?.acquire_execution_lock()?;
    let (store, mut metadata, _graph, approval, _state) =
        load_waiting_approval_step(base, task_id, step_id)?;
    let WaitingCheckpointStep::Review { step, .. } = approval else {
        bail!("step '{step_id}' is not a review approval checkpoint");
    };
    let review = parse_review_artifact(&step, store.read_artifact(&step.id)?)?;
    if !review.is_blocking(review_minimum(&metadata)) {
        bail!("review '{}' is not blocking", step.id);
    }
    let blockers: Vec<_> = review
        .blockers
        .iter()
        .filter(|b| b.impact.qualifies(review_minimum(&metadata)))
        .map(|b| b.issue.as_str())
        .collect();
    if blockers.is_empty() {
        bail!(
            "blocking review '{}' contains no validated blockers",
            step.id
        );
    }
    if metadata.in_plan_group() {
        let accepted = Some((
            metadata
                .latest_step_execution(step_id)
                .context("Missing Review")?
                .sequence,
            review_minimum(&metadata),
        ));
        if let Some(p) = metadata
            .parent_subtask
            .as_mut()
            .and_then(|p| p.workflow.as_mut())
        {
            p.review_override = accepted;
        }
        if let Some(g) = metadata.subtasks.as_mut().and_then(|s| s.workflow.as_mut()) {
            g.review_override = accepted;
        }
    }
    let warning = format!(
        "blocking review override accepted for '{}': {}",
        step.id,
        blockers.join(" | ")
    );
    metadata.update_step(&step.id, |step_meta| {
        if !step_meta.warnings.contains(&warning) {
            step_meta.warnings.push(warning.clone());
        }
    })?;
    complete_existing_step_artifact(&store, &mut metadata, &step)?;
    store.remove_question(step_id)?;
    store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
    Ok(TaskOutcome::from_store(&store, &metadata))
}

/// A blocked review can lose its question path and later recur with identical findings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReviewCheckpoint {
    pub artifact: ReviewResultV3,
    pub minimum: ReviewMinimum,
    question_path: Option<String>,
    attempt: u32,
    execution: Option<u32>,
}

impl ReviewCheckpoint {
    pub(crate) fn new(
        metadata: &TaskMetadata,
        step_id: &str,
        artifact: ReviewResultV3,
    ) -> Option<Self> {
        let step = metadata.step(step_id)?;
        Some(Self {
            artifact,
            minimum: review_minimum(metadata),
            question_path: step.pending_question.clone(),
            attempt: step.attempts,
            execution: metadata.latest_step_execution(step_id).map(|e| e.sequence),
        })
    }
}

pub(crate) struct ReviewSubmission<'a> {
    pub model: Option<&'a crate::task_options::RepairModel>,
    pub checkpoint: &'a ReviewCheckpoint,
    pub effort: Option<&'a str>,
    pub selected_indices: &'a [usize],
    pub feedback: &'a str,
}

pub(crate) fn submit_review_rework(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    submission: ReviewSubmission<'_>,
) -> Result<TaskOutcome> {
    let _lock = ArtifactStore::find_from(base, task_id)?
        .try_acquire_execution_lock()?
        .context("task busy, try again")?;
    let (store, mut metadata, graph, approval, state) =
        load_waiting_approval_step(base, task_id, step_id)?;
    let (step, implement_step) = match approval {
        WaitingCheckpointStep::Review {
            step,
            implement_step,
        } => (step, Some(implement_step)),
        WaitingCheckpointStep::Generic { step }
            if matches!(
                step.checkpoint_kind(),
                Some(StepCheckpointKind::ReviewResult)
            ) =>
        {
            (step, None)
        }
        _ => bail!("step '{step_id}' is not a review checkpoint"),
    };
    let original = store.read_artifact(step_id)?;
    let review = parse_review_artifact(&step, original.clone())?;
    let current = ReviewCheckpoint::new(&metadata, step_id, review).context("missing review")?;
    if &current != submission.checkpoint
        || (state == ApprovalStepState::WaitingForUser
            && !matches!(
                queued_question_presentation(&store, metadata.id, step_id)?,
                UserQuestionPresentation::ReviewApproval { review_step } if review_step == step_id
            ))
    {
        bail!("review checkpoint changed, reopen it before submitting rework");
    }
    let Some(implement_step) = implement_step else {
        if !current.artifact.blockers.is_empty() || !submission.selected_indices.is_empty() {
            bail!("review checkpoint does not support this rework");
        }
        let feedback = submission.feedback.trim();
        if feedback.is_empty() {
            bail!("Enter feedback to retry Review.");
        }
        retry_generic_checkpoint(&store, &mut metadata, step_id, feedback)?;
        store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
        return Ok(TaskOutcome::from_store(&store, &metadata));
    };
    let selected = submission.selected_indices;
    let (indices, mut lines): (Vec<_>, Vec<_>) = current
        .artifact
        .checklist()
        .into_iter()
        .filter(|row| selected.contains(&row.index))
        .map(|row| (row.index, row.feedback()))
        .unzip();
    if indices.len() != selected.len() {
        bail!("review selection contains duplicate or invalid indices");
    }
    let note = submission.feedback.trim();
    if !note.is_empty() {
        lines.push(note.to_owned());
    }
    if lines.is_empty() {
        bail!("Select a finding or enter feedback.");
    }
    let step = graph
        .step(&implement_step)
        .context("missing Implement step")?;
    let mut view = prospective_metadata(&store.storage_base()?, &metadata)?;
    let context = review_effort::submission_context(&mut view, step_id, step, submission.model)?;
    if let Some(model) = submission.model {
        metadata
            .runtime_options
            .get_or_insert_default()
            .repair_models
            .insert(
                crate::artifacts::configuration_id(&step.id).into(),
                model.clone(),
            );
    }
    let decision = context.resolve(&current.artifact, &indices, submission.effort);
    context.validate_decision(&decision)?;
    store.record_review_rework(
        step_id,
        &implement_step,
        &lines.join("\n"),
        false,
        original,
        Some(indices),
        Some(decision),
    )?;
    reset_rework_descendants(
        &store,
        &mut metadata,
        &graph,
        &implement_step,
        crate::artifacts::ReworkTrigger::Review,
    )?;
    store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
    Ok(TaskOutcome::from_store(&store, &metadata))
}

fn retry_generic_checkpoint(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step_id: &str,
    feedback: &str,
) -> Result<()> {
    if !feedback.is_empty() {
        store.append_step_retry_feedback(step_id, feedback)?;
    }
    if metadata.workflow_id == "plan_implement_review"
        && step_id == metadata.active_implementation()
    {
        let graph = metadata.runtime_graph().context("missing workflow graph")?;
        return reset_rework_descendants(
            store,
            metadata,
            &graph,
            step_id,
            crate::artifacts::ReworkTrigger::Checkpoint,
        );
    }
    metadata.update_step(step_id, |step_meta| {
        step_meta.reset_for_retry();
    })?;
    store.remove_question(step_id)?;
    Ok(())
}

pub fn reject_plan_approval(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    feedback: &str,
) -> Result<TaskOutcome> {
    reject_checkpoint(base, task_id, step_id, feedback, CheckpointSource::Command)
}

pub(crate) fn reject_checkpoint(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    feedback: &str,
    source: CheckpointSource,
) -> Result<TaskOutcome> {
    let feedback = feedback.trim();

    let _lock = ArtifactStore::find_from(base, task_id)?.acquire_execution_lock()?;
    let (store, mut metadata, graph, approval, _state) =
        load_waiting_approval_step(base, task_id, step_id)?;
    let action = metadata.action_id(step_id)?;
    let step_id = action.as_str();
    source.validate(&metadata, step_id, false)?;
    match approval {
        WaitingCheckpointStep::Plan { step } => {
            if step.id == "plan" {
                invalidate_plan_decisions(&mut metadata);
            }
            let revision = if !feedback.is_empty() || step.id == "replan" {
                Some(
                    store
                        .append_plan_revision(&step.id, step_id, feedback)?
                        .index,
                )
            } else {
                None
            };
            metadata.update_step(&step.id, |step_meta| {
                step_meta.reset_for_retry();
                step_meta.retry_state.planning_revision = revision;
            })?;
            store.publish_checkpoint_approval(&mut metadata, step_id)?;
            return Ok(TaskOutcome::from_store(&store, &metadata));
        }
        WaitingCheckpointStep::Review {
            step,
            implement_step,
        } => {
            let original = store.read_artifact(&step.id)?;
            let review = parse_review_artifact(&step, original.clone())?;
            let (feedback, indices) =
                qualifying_feedback(&review, review_minimum(&metadata), feedback)?;
            store.record_review_rework(
                &step.id,
                &implement_step,
                &feedback,
                false,
                original,
                Some(indices.clone()),
                Some(review_effort::snapshot(
                    &prospective_metadata(&store.storage_base()?, &metadata)?,
                    &graph,
                    &step.id,
                    &implement_step,
                    &review,
                    &indices,
                    None,
                )?),
            )?;
            reset_rework_descendants(
                &store,
                &mut metadata,
                &graph,
                &implement_step,
                crate::artifacts::ReworkTrigger::Review,
            )?;
        }
        WaitingCheckpointStep::Tests { step, .. } => {
            let outcome = prepare_task_test_rework(
                &store,
                &mut metadata,
                &graph,
                TaskTestReworkRequest::ManualCheckpointRejection {
                    tests_step: &step.id,
                    feedback,
                },
            )?;
            if !matches!(outcome, TaskTestReworkOutcome::Applied(_)) {
                bail!("step '{}' is no longer eligible for test rework", step.id);
            }
        }
        WaitingCheckpointStep::Failure { step } => {
            let error = metadata
                .step(&step.id)
                .and_then(|step_meta| step_meta.error.as_deref())
                .unwrap_or_default()
                .to_owned();
            if is_git_tool_step(&graph, &step.id) {
                remember_git_retry_patch(&store, &mut metadata, &step.id)?;
            }
            store.append_failure_retry(&step.id, feedback, &error, false)?;
            if metadata.workflow_id == "plan_implement_review"
                && step.id == metadata.active_implementation()
            {
                metadata.step_mut(&step.id)?.retry_state.next_retry =
                    Some(crate::artifacts::RetryCause::Manual);
            }
            metadata.update_step(&step.id, |step_meta| {
                step_meta.reset_for_retry();
            })?;
            store.publish_checkpoint_approval(&mut metadata, step_id)?;
            return Ok(TaskOutcome::from_store(&store, &metadata));
        }
        WaitingCheckpointStep::Generic { step } => {
            if step.id == "refactor" && metadata.pending_no_change_approval("refactor").is_some() {
                refactor::restore(base, &store, &mut metadata)?;
                metadata.step_mut("refactor")?.retry_state.no_change = None;
                metadata.update_step("refactor", StepTaskMetadata::mark_skipped)?;
                store.publish_checkpoint_approval(&mut metadata, "refactor")?;
            } else {
                if metadata.pending_no_change_approval(&step.id).is_some()
                    && plan_subtasks::removes_baseline(&metadata, &step.id)
                {
                    let path = checkpoint_worktree(base, &store, &mut metadata)?;
                    verify_no_change(&metadata, &path)?;
                    let patch = plan_subtasks::effective_patch(&store, &metadata, &step.id)?;
                    let applied = GitRepo::apply_patch_three_way_stdin_at(&path, &patch)?;
                    anyhow::ensure!(applied.success, "Cannot restore inherited patch");
                    store.write_final_patch(&patch)?;
                }
                retry_generic_checkpoint(&store, &mut metadata, &step.id, feedback)?;
            }
        }
        WaitingCheckpointStep::ConflictScopeApproval { step } => {
            conflict_scope::decide(&store, &mut metadata, &step, Some(feedback))?;
            return Ok(TaskOutcome::from_store(&store, &metadata));
        }
        WaitingCheckpointStep::GitConflictResolution { .. }
        | WaitingCheckpointStep::GitConflictRecovery { .. } => {
            bail!("retry is unsupported for conflict resolution checkpoints");
        }
    }
    store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
    Ok(TaskOutcome::from_store(&store, &metadata))
}

pub fn dismiss_plan_approval(base: &Utf8Path, task_id: Uuid, step_id: &str) -> Result<TaskOutcome> {
    let _lock = ArtifactStore::find_from(base, task_id)?.acquire_execution_lock()?;
    let (store, mut metadata) =
        mark_checkpoint_dismissed(base, task_id, step_id, CheckpointSource::Command)?;
    blocked_worktree::block(&store, &mut metadata, None)?;
    Ok(TaskOutcome::from_store(&store, &metadata))
}

pub(crate) fn dismiss_checkpoint_for_dashboard(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    displayed: Option<DisplayedConflictReview>,
    question: Option<String>,
) -> Result<()> {
    let _lock = ArtifactStore::find_from(base, task_id)?.acquire_execution_lock()?;
    let (store, mut metadata) = mark_checkpoint_dismissed(
        base,
        task_id,
        step_id,
        CheckpointSource::Dashboard(displayed, None, question),
    )?;
    // The dashboard reconciliation worker performs the potentially long capture.
    metadata.worktree_recovery_error = None;
    store.set_task_status(&mut metadata, TaskStatus::Blocked)
}

fn mark_checkpoint_dismissed(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    source: CheckpointSource,
) -> Result<(ArtifactStore, TaskMetadata)> {
    let (store, mut metadata, _graph, approval, state) =
        load_waiting_approval_step(base, task_id, step_id)?;
    let action = metadata.action_id(step_id)?;
    let step_id = action.as_str();
    source.validate(&metadata, step_id, false)?;
    if state == ApprovalStepState::Blocked {
        store.remove_question(step_id)?;
        return Ok((store, metadata));
    }
    match approval {
        WaitingCheckpointStep::Plan { step } => {
            store.remove_question(&step.id)?;
            metadata.update_step(&step.id, |step_meta| {
                step_meta.mark_blocked("plan approval dismissed".to_owned());
            })?;
        }
        WaitingCheckpointStep::Review { step, .. } => {
            store.remove_question(&step.id)?;
            metadata.update_step(&step.id, |step_meta| {
                step_meta.mark_blocked("review blocked the workflow".to_owned());
            })?;
        }
        WaitingCheckpointStep::Tests { step, .. } => {
            store.remove_question(&step.id)?;
            metadata.update_step(&step.id, |step_meta| {
                step_meta.mark_blocked("workflow tests failed".to_owned());
            })?;
        }
        WaitingCheckpointStep::Failure { step } => {
            store.remove_question(&step.id)?;
            let message = metadata
                .step(&step.id)
                .and_then(|step_meta| step_meta.error.clone())
                .unwrap_or_else(|| "step failure blocked the workflow".to_owned());
            metadata.update_step(&step.id, |step_meta| {
                step_meta.mark_blocked(message);
            })?;
        }
        WaitingCheckpointStep::Generic { step } => {
            store.remove_question(&step.id)?;
            metadata.update_step(&step.id, |step_meta| {
                step_meta.mark_blocked("checkpoint blocked the workflow".to_owned());
            })?;
        }
        WaitingCheckpointStep::ConflictScopeApproval { step } => {
            metadata = store.mutate_current_metadata(|current| {
                let meta = current.step_mut(&step.id)?;
                meta.pending_question = None;
                meta.mark_blocked("extra conflict changes await review".into());
                current.set_status(TaskStatus::Blocked);
                Ok(true)
            })?;
        }
        WaitingCheckpointStep::GitConflictResolution { step } => {
            store.remove_question(&step.id)?;
            metadata.update_step(&step.id, |step_meta| {
                step_meta.mark_blocked("conflict resolution blocked the workflow".to_owned());
            })?;
        }
        WaitingCheckpointStep::GitConflictRecovery { step } => {
            store.remove_question(&step.id)?;
        }
    }
    Ok((store, metadata))
}

enum WaitingCheckpointStep {
    Plan { step: Step },
    Review { step: Step, implement_step: String },
    Tests { step: Step },
    Failure { step: Step },
    Generic { step: Step },
    ConflictScopeApproval { step: Step },
    GitConflictResolution { step: Step },
    GitConflictRecovery { step: Step },
}

impl WaitingCheckpointStep {
    fn presentation(&self) -> UserQuestionPresentation {
        match self {
            Self::Plan { step } => UserQuestionPresentation::PlanApproval {
                plan_step: step.id.clone(),
            },
            Self::Review { step, .. } => UserQuestionPresentation::ReviewApproval {
                review_step: step.id.clone(),
            },
            Self::Tests { step, .. } | Self::Generic { step } => {
                UserQuestionPresentation::Checkpoint {
                    step: step.id.clone(),
                }
            }
            Self::Failure { step } => UserQuestionPresentation::Failure {
                step: step.id.clone(),
            },
            Self::ConflictScopeApproval { step } => {
                UserQuestionPresentation::ConflictScopeApproval {
                    step: step.id.clone(),
                }
            }
            Self::GitConflictResolution { step } | Self::GitConflictRecovery { step } => {
                UserQuestionPresentation::GitConflictResolution {
                    step: step.id.clone(),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApprovalStepState {
    WaitingForUser,
    Blocked,
}

fn load_waiting_approval_step(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
) -> Result<(
    ArtifactStore,
    TaskMetadata,
    WorkflowGraph,
    WaitingCheckpointStep,
    ApprovalStepState,
)> {
    let (store, metadata, graph, step, state) = load_approval_step(base, task_id, step_id)?;
    let action = metadata.action_id(step_id)?;
    let step_id = action.as_str();
    if state == ApprovalStepState::Blocked {
        let approval = blocked_checkpoint_step(&store, &metadata, &graph, &step)?
            .or_else(|| {
                let git_step = git_conflict_recovery_step(&store, &metadata, &graph)?;
                (git_step == step.id)
                    .then_some(WaitingCheckpointStep::GitConflictRecovery { step: step.clone() })
            })
            .ok_or_else(|| anyhow!("step '{step_id}' is not an actionable blocked checkpoint"))?;
        return Ok((store, metadata, graph, approval, state));
    }
    if step.checkpoint_kind() == Some(StepCheckpointKind::WorkflowPlan) {
        let execution = metadata
            .latest_step_execution(step_id)
            .context("Missing planning execution")?;
        anyhow::ensure!(
            metadata.step(step_id).is_some_and(|s| {
                s.attempts == execution.attempt
                    && s.pending_question.as_deref().is_some_and(|path| {
                        Utf8Path::new(path).parent()
                            == Some(Utf8Path::new(&execution.execution_dir))
                    })
            }),
            "Planning question changed. Reopen the approval."
        );
    }
    let presentation = queued_question_presentation(&store, metadata.id, step_id)?;
    if let UserQuestionPresentation::ConflictScopeApproval { step: ref owner } = presentation {
        anyhow::ensure!(
            owner == step_id && conflict_scope::pending(&metadata, step_id),
            "invalid extra changes checkpoint"
        );
        return Ok((
            store,
            metadata,
            graph,
            WaitingCheckpointStep::ConflictScopeApproval { step },
            state,
        ));
    }
    anyhow::ensure!(
        !conflict_scope::active(&metadata, step_id),
        "this question is not an extra changes checkpoint"
    );
    if let UserQuestionPresentation::Failure {
        step: presentation_step,
    } = &presentation
    {
        if presentation_step != step_id {
            bail!("failure checkpoint step '{step_id}' references '{presentation_step}'");
        }
        return Ok((
            store,
            metadata,
            graph,
            WaitingCheckpointStep::Failure { step },
            state,
        ));
    }
    if let UserQuestionPresentation::GitConflictResolution {
        step: presentation_step,
    } = &presentation
    {
        if presentation_step != step_id {
            bail!(
                "conflict resolution checkpoint step '{step_id}' references '{presentation_step}'"
            );
        }
        if !is_git_tool_step(&graph, step_id) {
            bail!("step '{step_id}' is not a git conflict resolution checkpoint");
        }
        return Ok((
            store,
            metadata,
            graph,
            WaitingCheckpointStep::GitConflictResolution { step },
            state,
        ));
    }
    match step.checkpoint_kind() {
        Some(StepCheckpointKind::WorkflowPlan) if !matches!(&presentation, UserQuestionPresentation::PlanApproval { plan_step } if plan_step == step_id) =>
        {
            bail!("step '{step_id}' requires an answer to the planning question")
        }
        Some(StepCheckpointKind::WorkflowPlan) => Ok((
            store,
            metadata,
            graph,
            WaitingCheckpointStep::Plan { step },
            state,
        )),
        Some(StepCheckpointKind::ReviewResult) => {
            let review = parse_review_artifact(&step, store.read_artifact(&step.id)?)?;
            if review.blockers.is_empty() {
                return Ok((
                    store,
                    metadata,
                    graph,
                    WaitingCheckpointStep::Generic { step },
                    state,
                ));
            }
            let Ok(implement_step) = review_rework_implement_step(&graph, &step) else {
                return Ok((
                    store,
                    metadata,
                    graph,
                    WaitingCheckpointStep::Generic { step },
                    state,
                ));
            };
            Ok((
                store,
                metadata,
                graph,
                WaitingCheckpointStep::Review {
                    step,
                    implement_step,
                },
                state,
            ))
        }
        None if classify_failed_test(&store, &graph, &step.id)?.is_some() => Ok((
            store,
            metadata,
            graph,
            WaitingCheckpointStep::Tests { step },
            state,
        )),
        None if !matches!(step.kind, StepKind::AskUser { .. }) => Ok((
            store,
            metadata,
            graph,
            WaitingCheckpointStep::Generic { step },
            state,
        )),
        None => bail!("step '{step_id}' is not a checkpoint step"),
    }
}

fn blocked_checkpoint_step(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    step: &Step,
) -> Result<Option<WaitingCheckpointStep>> {
    if metadata.automatic_split_recovery().is_some() {
        return Ok(None);
    }
    let Some(step_meta) = metadata.step(&step.id) else {
        return Ok(None);
    };
    if !matches!(step_meta.status, StepStatus::Blocked | StepStatus::Failed) {
        return Ok(None);
    }
    if conflict_scope::pending(metadata, &step.id) {
        return Ok(Some(WaitingCheckpointStep::ConflictScopeApproval {
            step: step.clone(),
        }));
    }
    // Resolver edits are still present. A generic failure checkpoint would
    // allow Continue to skip scope validation and carry the edits forward.
    if step_meta.retry_state.conflict_review.is_some()
        || metadata.latest_step_execution(&step.id).is_some_and(|r| {
            store
                .root()
                .join(&r.execution_dir)
                .join(PENDING_CONFLICT)
                .exists()
        })
    {
        return Ok(None);
    }
    if matches!(step.kind, StepKind::AskUser { .. }) {
        return Ok(None);
    }
    if git_conflict_resolution_result_path(store, &step.id).exists()
        && is_git_tool_step(graph, &step.id)
        && git_step_original_patch_path_for_metadata(store, step_meta).exists()
    {
        return Ok(Some(WaitingCheckpointStep::GitConflictResolution {
            step: step.clone(),
        }));
    }
    if is_git_tool_step(graph, &step.id)
        && git_step_original_patch_path_for_metadata(store, step_meta).exists()
        && git_step_has_conflict_recovery_evidence(metadata, step_meta)
    {
        return Ok(None);
    }
    // Losing the file after dismissal must not turn approval into a skippable failure.
    if step.checkpoint_kind() == Some(StepCheckpointKind::WorkflowPlan)
        && step_meta.error.as_deref() == Some("plan approval dismissed")
    {
        return Ok(Some(WaitingCheckpointStep::Plan { step: step.clone() }));
    }
    if !step_has_successful_artifact(store, metadata, step) {
        if step_meta
            .error
            .as_deref()
            .is_some_and(|error| !error.is_empty())
        {
            return Ok(Some(WaitingCheckpointStep::Failure { step: step.clone() }));
        }
        return Ok(None);
    }
    match step.checkpoint_kind() {
        Some(StepCheckpointKind::WorkflowPlan) => {
            return Ok(Some(WaitingCheckpointStep::Plan { step: step.clone() }));
        }
        Some(StepCheckpointKind::ReviewResult) => {
            let Ok(review_value) = store.read_artifact(&step.id) else {
                return Ok(None);
            };
            let Ok(review) = parse_review_artifact(step, review_value) else {
                return Ok(None);
            };
            if review.blockers.is_empty() {
                return Ok(None);
            }
            let Ok(implement_step) = review_rework_implement_step(graph, step) else {
                return Ok(None);
            };
            return Ok(Some(WaitingCheckpointStep::Review {
                step: step.clone(),
                implement_step,
            }));
        }
        None => {}
    }
    if classify_failed_test(store, graph, &step.id)?.is_some() {
        return Ok(Some(WaitingCheckpointStep::Tests { step: step.clone() }));
    }
    if step_meta.error.as_deref() == Some("checkpoint blocked the workflow") {
        return Ok(Some(WaitingCheckpointStep::Generic { step: step.clone() }));
    }
    Ok(None)
}

fn queued_question_presentation(
    store: &ArtifactStore,
    task_id: Uuid,
    step_id: &str,
) -> Result<UserQuestionPresentation> {
    let question = read_json::<QueuedUserQuestion>(store.question_path(step_id))?;
    anyhow::ensure!(
        question.step_id == step_id && question.task_id == task_id,
        "Question identity changed"
    );
    Ok(question.presentation)
}

fn git_conflict_resolution_result_path(store: &ArtifactStore, step_id: &str) -> Utf8PathBuf {
    latest_step_execution_file(store, step_id, GIT_CONFLICT_RESULT_FILE)
}

fn accept_git_conflict_resolution_checkpoint(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
) -> Result<()> {
    record_step_auxiliary_json(
        store,
        metadata,
        &step.id,
        GIT_CONFLICT_CONTINUATION_FILE,
        &GitConflictResolutionContinuation {
            accepted_at: OffsetDateTime::now_utc(),
        },
        StepAuxiliaryArtifactKind::Output,
    )?;
    metadata.update_step(&step.id, |step_meta| {
        step_meta.status = StepStatus::Running;
        step_meta.error = None;
        step_meta.completed_at = None;
    })?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

fn load_approval_step(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
) -> Result<(
    ArtifactStore,
    TaskMetadata,
    WorkflowGraph,
    Step,
    ApprovalStepState,
)> {
    let store = ArtifactStore::find_from(base, task_id)?;
    let metadata = store.read_metadata()?;
    let action = metadata.action_id(step_id)?;
    let step_id = action.as_str();
    let state = match metadata.status {
        TaskStatus::WaitingForUser => ApprovalStepState::WaitingForUser,
        TaskStatus::Blocked => ApprovalStepState::Blocked,
        status => bail!(
            "task '{task_id}' is not waiting for user input or blocked; current status is {status:?}"
        ),
    };
    let graph = metadata
        .runtime_graph()
        .ok_or_else(|| anyhow!("task metadata does not contain a workflow graph snapshot"))?;
    let step = graph
        .step(step_id)
        .ok_or_else(|| anyhow!("workflow graph does not contain step '{step_id}'"))?
        .clone();
    let step_meta = metadata
        .step(step_id)
        .ok_or_else(|| anyhow!("task metadata does not contain step '{step_id}'"))?;
    match state {
        ApprovalStepState::WaitingForUser if step_meta.status != StepStatus::WaitingForUser => {
            bail!(
                "step '{step_id}' is not waiting for user input; current status is {:?}",
                step_meta.status
            );
        }
        ApprovalStepState::Blocked
            if !matches!(step_meta.status, StepStatus::Blocked | StepStatus::Failed) =>
        {
            bail!(
                "step '{step_id}' is not blocked; current status is {:?}",
                step_meta.status
            );
        }
        _ => {}
    }
    Ok((store, metadata, graph, step, state))
}

fn complete_existing_step_artifact(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    step: &Step,
) -> Result<()> {
    let output = match step.artifact_format {
        StepArtifactFormat::Json => HarnessOutput::Json(store.read_artifact(&step.id)?),
        StepArtifactFormat::Markdown => {
            HarnessOutput::Markdown(store.read_markdown_artifact(&step.id)?)
        }
    };
    write_completed_artifact(store, metadata, step, &output)
}

pub fn cleanup_task(base: &Utf8Path, task_id: Uuid) -> Result<()> {
    cleanup_task_inner(base, task_id, CleanupTaskMode::Normal).map(|_| ())
}

pub fn cleanup_task_forced(base: &Utf8Path, task_id: Uuid) -> Result<()> {
    cleanup_task_inner(base, task_id, CleanupTaskMode::Forced).map(|_| ())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CleanupTaskMode {
    Normal,
    Forced,
    Age(OffsetDateTime),
}

// Read the timestamps here without coupling cleanup to the TUI session schema.
// A terminal checkpoint can be newer than session.json after a crash.
fn ask_activity_since(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    cutoff: OffsetDateTime,
) -> Result<bool> {
    #[derive(serde::Deserialize)]
    struct Session {
        updated_at: OffsetDateTime,
    }
    #[derive(serde::Deserialize)]
    struct Checkpoint {
        completed_at: OffsetDateTime,
    }
    if !metadata.is_user_ask() {
        return Ok(false);
    }
    for execution in &metadata.step_executions {
        let dir = store
            .root()
            .join("ask-chat")
            .join(execution.sequence.to_string());
        let session = dir.join("session.json");
        let checkpoint = dir.join("terminal-result.json");
        if (session.try_exists()?
            && crate::artifacts::read_json::<Session>(session)?.updated_at >= cutoff)
            || (checkpoint.try_exists()?
                && crate::artifacts::read_json::<Checkpoint>(checkpoint)?.completed_at >= cutoff)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn cleanup_task_inner(base: &Utf8Path, task_id: Uuid, mode: CleanupTaskMode) -> Result<bool> {
    let store = ArtifactStore::find_from(base, task_id)?;
    store.ensure_not_borrowed()?;
    let execution_lock = match store.try_acquire_execution_lock()? {
        Some(lock) => Some(lock),
        None if mode == CleanupTaskMode::Forced => None,
        None if matches!(mode, CleanupTaskMode::Age(_)) => return Ok(false),
        None => bail!(
            "refusing to clean task '{task_id}' while it has an active execution owner; wait for the task to finish and retry"
        ),
    };
    let _enqueue = if matches!(mode, CleanupTaskMode::Age(_)) {
        Some(crate::queue::QueueStore::new(base.to_owned()).acquire_task_delivery_enqueue_lock()?)
    } else {
        None
    };
    let metadata = store.read_metadata()?;
    if let CleanupTaskMode::Age(cutoff) = mode
        && (metadata.updated_at >= cutoff
            || ask_activity_since(&store, &metadata, cutoff)?
            || crate::checkout_gate::owns(base, &metadata)?)
    {
        return Ok(false);
    }
    let is_running = metadata.status.is_running();
    if mode != CleanupTaskMode::Forced && metadata.in_plan_group() {
        if !plan_subtasks::cleanup_ready(&store, &metadata)? {
            if matches!(mode, CleanupTaskMode::Age(_)) {
                return Ok(false);
            }
            bail!("Plan group awaits verified completion and delivery");
        }
        if metadata.plan_group().is_some() {
            plan_subtasks::record_parent_cleanup(&store, &metadata)?;
        }
    }
    if is_running && mode != CleanupTaskMode::Forced {
        return match mode {
            CleanupTaskMode::Age(_) => Ok(false),
            CleanupTaskMode::Normal => bail!("refusing to clean running task '{task_id}'"),
            CleanupTaskMode::Forced => unreachable!(),
        };
    }
    if !is_running
        && execution_lock.is_some()
        && let Ok(repo) = GitRepo::require(&metadata.target)
    {
        repo.release_pooled_worktrees_for_run(task_id)?;
        // Also handles an exit after publishing restored metadata but before ref cleanup.
        crate::git::recovery::release_head(&repo.root, task_id)?;
    }
    std::fs::remove_dir_all(store.root())?;
    Ok(true)
}

pub fn cleanup_tasks_older_than(base: &Utf8Path, cutoff: OffsetDateTime) -> Result<usize> {
    let tasks_dir = tasks_root(base);
    if !tasks_dir.exists() {
        return Ok(0);
    }

    let mut removed = 0;
    let mut skipped = Vec::new();
    for entry in fs::read_dir(tasks_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = utf8_path_buf(entry.path(), "task path")?;
        let metadata_path = task_metadata_path(&path);
        if !metadata_path.exists() {
            continue;
        }
        let Some(metadata) =
            read_execution_task_metadata_or_quarantine(&metadata_path, "task metadata")
        else {
            skipped.push(metadata_path);
            continue;
        };
        if metadata.status.is_running() {
            continue;
        }
        if metadata.updated_at < cutoff {
            match cleanup_task_inner(base, metadata.id, CleanupTaskMode::Age(cutoff)) {
                Ok(true) => removed += 1,
                Ok(false) => {}
                Err(error) if error.is::<crate::artifacts::UnsupportedRecord>() => {
                    skipped.push(metadata_path)
                }
                Err(error) => return Err(error.context(format!("cleaning task {}", metadata.id))),
            }
        }
    }
    if !skipped.is_empty() {
        eprintln!(
            "skipped {} task records during cleanup: {}",
            skipped.len(),
            skipped
                .iter()
                .map(|path| path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    Ok(removed)
}

fn prepare_target(target: &Utf8Path) -> Result<GitRepo> {
    let repo = GitRepo::discover(target)?
        .ok_or_else(|| anyhow!("workflow tasks require a git target: {target}"))?;
    repo.ensure_forgra_excluded()?;
    Ok(repo)
}

fn capture_prompt_snapshot(metadata: &mut TaskMetadata, graph: &WorkflowGraph) -> Result<()> {
    if metadata.prompt_snapshot.is_some() || metadata.kind != TaskKind::Workflow {
        return Ok(());
    }
    let catalog = PromptCatalog::load_for_target(&metadata.target)
        .with_context(|| "loading project prompt catalog")?;
    metadata.prompt_snapshot = Some(Box::new(
        catalog.snapshot_for_steps(&metadata.workflow_id, graph.steps()),
    ));
    Ok(())
}

fn run_workflow_plan_preflight(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    repo: &GitRepo,
    cwd: &Utf8Path,
    step_id: &str,
    attempt: u32,
    logs: &mut StepLogBuffer,
) -> Result<()> {
    let target_head = repo.head_sha()?;
    let message =
        format!("workflow plan preflight: resetting worktree to target HEAD {target_head}");
    logs.append_stdout_log(&message);
    store.append_attempt_transcript_event(
        step_id,
        attempt,
        &TranscriptEvent::tool_output(
            Some("workflow/stdout".to_owned()),
            Some("workflow".to_owned()),
            format!("{message}\n"),
        ),
    )?;
    GitRepo::reset_worktree_to(cwd, &target_head).with_context(|| {
        format!("resetting workflow plan worktree to target HEAD {target_head}")
    })?;
    apply_subtask_parent_patch_to_worktree(store, metadata, cwd, logs, "workflow plan preflight")
}

fn apply_subtask_parent_patch_to_worktree(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    cwd: &Utf8Path,
    logs: &mut StepLogBuffer,
    context: &str,
) -> Result<()> {
    let Some(parent) = &metadata.parent_subtask else {
        return Ok(());
    };
    if parent.workflow.is_some() {
        let patch = plan_subtasks::baseline(&store.storage_base()?, metadata)?;
        let inherited = store.inherited_patch_path();
        if inherited.exists() {
            anyhow::ensure!(fs::read(&inherited)? == patch, "Inherited patch changed");
        } else {
            crate::artifacts::write_atomic_bytes(&inherited, &patch)?;
        }
        if !crate::git::is_blank_patch(&patch) {
            let apply = GitRepo::apply_patch_three_way_at(cwd, &inherited)?;
            logs.push_git_output(&apply);
            anyhow::ensure!(apply.success, "Failed to replay inherited implementation");
        }
        return Ok(());
    }
    let parent_store = ArtifactStore::find_from(&store.storage_base()?, parent.parent_task_id)?;
    let patch_path = parent_store.final_patch_path();
    // Siblings may replace the aggregate as soon as it has been read. Keep the
    // same snapshot for replay and recovery, including an empty baseline.
    let patch = read_optional_preflight_patch(&patch_path)?.unwrap_or_default();
    let inherited = store.inherited_patch_path();
    crate::artifacts::write_atomic_bytes(&inherited, &patch)?;
    if crate::git::is_blank_patch(&patch) {
        return Ok(());
    }
    logs.push_stdout(&format!(
        "{context}: replaying parent subtask aggregate patch {patch_path}"
    ));
    let apply = GitRepo::apply_patch_three_way_at(cwd, &inherited)?;
    logs.push_git_output(&apply);
    if !apply.success {
        bail!(
            "{context}: parent subtask aggregate patch replay failed: {}",
            apply.stderr.trim()
        );
    }
    Ok(())
}

fn apply_subtask_parent_patch_after_refresh(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    cwd: &Utf8Path,
    logs: &mut StepLogBuffer,
    apply_parent_patch: bool,
) -> Result<LifecycleWorktreeRefreshOutcome> {
    if !apply_parent_patch {
        return Ok(LifecycleWorktreeRefreshOutcome::Ready);
    }
    match apply_subtask_parent_patch_to_worktree(
        store,
        metadata,
        cwd,
        logs,
        "workflow lifecycle refresh",
    ) {
        Ok(()) => Ok(LifecycleWorktreeRefreshOutcome::Ready),
        Err(error) => Ok(LifecycleWorktreeRefreshOutcome::Blocked(format!(
            "{error:#}"
        ))),
    }
}

fn refresh_final_patch_from_worktree(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    cwd: &Utf8Path,
) -> Result<()> {
    let refreshed_patch = GitRepo::diff_binary(cwd)?;
    store.write_final_patch(&refreshed_patch)?;
    if plan_subtasks::before_first_mutation(metadata)
        && let Some(member) = metadata
            .parent_subtask
            .as_mut()
            .and_then(|p| p.workflow.as_mut())
    {
        // An approved resolution may match HEAD, in which case final.patch is absent.
        member.refreshed_digest = Some(crate::hashing::sha256_hex(&refreshed_patch));
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
    }
    Ok(())
}

fn task_has_mutating_progress(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
) -> Result<bool> {
    if store.final_patch_path().exists()
        || metadata
            .plan_member()
            .is_some_and(|p| p.refreshed_digest.is_some())
    {
        return Ok(true);
    }
    graph.steps().iter().try_fold(false, |found, step| {
        if found || step.mode != StepMode::Mutating {
            return Ok(found);
        }
        let Some(step_meta) = metadata.step(&step.id) else {
            return Ok(false);
        };
        Ok((step_meta.attempts > 0
            && (metadata.plan_member().is_none()
                || metadata.latest_step_execution(&step.id).is_some()))
            || !matches!(step_meta.status, StepStatus::Pending | StepStatus::Skipped))
    })
}

fn subtask_parent_patch_applies_after_refresh(
    metadata: &TaskMetadata,
    preserve_edits: bool,
) -> bool {
    metadata.parent_subtask.is_some() && !preserve_edits
}

fn persist_subtask_cumulative_patch(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    cwd: &Utf8Path,
) -> Result<()> {
    if metadata.parent_subtask.is_none() || metadata.no_change().is_some() {
        return Ok(());
    }
    let patch = GitRepo::diff_binary(cwd)?;
    store.write_final_patch(&patch)?;
    Ok(())
}

fn run_worktree(
    metadata: &TaskMetadata,
    repo: &GitRepo,
    worktrees: &WorktreeConfig,
) -> Result<Utf8PathBuf> {
    if let Some(worktree) = single_retained_worktree(metadata) {
        retained_worktree_owner(metadata, repo, &worktree)?;
        return Ok(worktree);
    }

    if let Some(existing) = repo.restoring_worktree(metadata.id, TASK_WORKTREE_STEP_ID)? {
        return Ok(existing);
    }
    if worktrees.reuse {
        repo.acquire_pooled_worktree(metadata.id, TASK_WORKTREE_STEP_ID)
    } else {
        repo.create_worktree(metadata.id, TASK_WORKTREE_STEP_ID)
    }
}

pub(crate) fn retained_worktree_owner(
    metadata: &TaskMetadata,
    repo: &GitRepo,
    path: &Utf8Path,
) -> Result<String> {
    let recovery_step = path.file_name().filter(|name| {
        name.strip_prefix("run-")
            .is_some_and(|id| Uuid::parse_str(id).is_ok())
            && path == crate::artifacts::worktree_root(&repo.root, metadata.id, name)
    });
    let steps = metadata
        .steps
        .iter()
        .filter(|step| step.worktree.as_deref() == Some(path));
    for step in std::iter::once(TASK_WORKTREE_STEP_ID)
        .chain(recovery_step)
        .chain(steps.map(|s| s.id.as_str()))
    {
        if repo.owns_task_worktree(path, metadata.id, step)? {
            return Ok(step.to_owned());
        }
    }
    bail!("cannot verify ownership of retained worktree {path}")
}

fn single_retained_worktree(metadata: &TaskMetadata) -> Option<Utf8PathBuf> {
    let mut worktrees = metadata
        .steps
        .iter()
        .filter_map(|step| step.worktree.clone())
        .filter(|worktree| worktree.exists())
        .collect::<Vec<_>>();
    worktrees.sort();
    worktrees.dedup();
    (worktrees.len() == 1).then(|| worktrees.remove(0))
}

fn workflow_plan_preflight_applies(step: &Step) -> bool {
    matches!(step.kind, StepKind::Harness)
        && step.checkpoint_kind() == Some(StepCheckpointKind::WorkflowPlan)
}

fn workflow_lifecycle_refresh_applies(step: &Step) -> bool {
    step.harness_role != Some(HarnessRole::Refactor)
        && !workflow_implement_preflight_applies(step)
        && !matches!(
            step.kind,
            StepKind::Tool {
                tool: ToolSpec::Git { .. }
            }
        )
}

fn strict_read_only_step(step: &Step) -> bool {
    step.mode != StepMode::Mutating && !step.allow_read_only_mutations
}

pub(crate) fn latest_execution_was_strict_read_only(
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
) -> bool {
    metadata
        .step_executions
        .iter()
        .filter(|execution| execution.role != Some(HarnessRole::ConflictResolution))
        .max_by_key(|execution| execution.sequence)
        .and_then(|execution| graph.step(&execution.step_id))
        .is_some_and(strict_read_only_step)
}

fn read_durable_task_patch(store: &ArtifactStore) -> Result<Vec<u8>> {
    let path = store.final_patch_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    fs::read(&path).with_context(|| format!("reading durable task patch {path}"))
}

fn restore_durable_task_patch(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    cwd: &Utf8Path,
    process_cwd: &Utf8Path,
    options: &GraphExecutionOptions,
) -> Result<()> {
    let worktree_head = GitRepo::head_sha_at(cwd)?;
    // Before a child's first mutation its durable baseline is the parent patch
    // replayed at preflight. Plan approval can cross a process restart.
    let patch =
        if metadata.plan_member().is_some() && plan_subtasks::before_first_mutation(metadata) {
            plan_subtasks::initial_patch(store, metadata)?
        } else if metadata.parent_subtask.is_some()
            && metadata.plan_member().is_none()
            && !task_has_mutating_progress(store, metadata, graph)?
        {
            read_optional_preflight_patch(&store.inherited_patch_path())?.unwrap_or_default()
        } else {
            read_durable_task_patch(store)?
        };
    let touched_paths = GitRepo::patch_touched_paths_from_bytes(&patch);
    shutdown_codex_process_before_worktree_reset(options)?;
    GitRepo::reset_worktree_to(cwd, &worktree_head).with_context(|| {
        format!("resetting strict read-only worktree to captured HEAD {worktree_head}")
    })?;
    ensure_task_process_cwd(process_cwd)?;
    if crate::git::is_blank_patch(&patch) {
        return Ok(());
    }
    let apply = GitRepo::apply_patch_three_way_stdin_at(cwd, &patch)?;
    if !apply.success {
        bail!(
            "replaying durable task patch failed: {}",
            git_command_output_text(&apply)
        );
    }
    validate_workflow_conflict_resolution(cwd, &worktree_head, &touched_paths)
}

fn workflow_implement_preflight_applies(step: &Step) -> bool {
    matches!(step.kind, StepKind::Harness)
        && step.mode == StepMode::Mutating
        && step.harness_role == Some(HarnessRole::WorkflowImplement)
}

fn release_completed_run_worktree(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    repo: &GitRepo,
    run_worktree: &Utf8Path,
) -> Result<()> {
    let task_id = metadata.id;
    let mut changed = false;
    let mut released = Vec::new();

    if repo.release_pooled_worktree(run_worktree, task_id, TASK_WORKTREE_STEP_ID)? {
        released.push(run_worktree.to_path_buf());
    } else {
        for step in &metadata.steps {
            if let Some(worktree) = step.worktree.as_ref()
                && worktree == run_worktree
                && repo.release_pooled_worktree(worktree, task_id, &step.id)?
            {
                released.push(worktree.clone());
                break;
            }
        }
    }

    for worktree in released {
        for step in &mut metadata.steps {
            if step.worktree.as_ref() == Some(&worktree) {
                step.worktree = None;
                changed = true;
            }
        }
    }

    if changed {
        metadata.touch();
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
    }
    Ok(())
}

fn render_prompt(step: &Step, graph: &WorkflowGraph, store: &ArtifactStore) -> Result<String> {
    let (prompt, _) = render_lifecycle_prompt(step, graph, store)?;
    Ok(prompt_with_user_answers(prompt, store, step, 0)?.0)
}

fn render_lifecycle_prompt(
    step: &Step,
    graph: &WorkflowGraph,
    store: &ArtifactStore,
) -> Result<(String, Option<OffsetDateTime>)> {
    let task_metadata = store.read_metadata()?;
    let catalog = PromptCatalog::load_for_target(&task_metadata.target)?;
    let snapshot = task_metadata.prompt_snapshot.as_deref();
    let successful_at = task_metadata
        .step(&step.id)
        .and_then(|s| s.retry_state.last_success_at);
    let is_current = |requested_at| successful_at.is_none_or(|at| requested_at > at);
    let review_reworks = store.review_reworks_for_step(&step.id)?;
    let latest_review = review_reworks.last().filter(|r| is_current(r.requested_at));
    let tests = store
        .latest_test_rework(&step.id)?
        .filter(|r| is_current(r.requested_at));
    let latest_test = tests.as_ref().map(|rework| rework.requested_at);
    let latest_review_at = latest_review.map(|rework| rework.requested_at);
    let rework_at = latest_test.max(latest_review_at);
    let mut prompt = catalog_step_prompt(step, graph, store, rework_at.is_none())?;
    if let Some(g) = task_metadata.plan_group()
        && step.id == task_metadata.active_implementation()
    {
        let context = plan_subtasks::integration_context(store, &task_metadata)?;
        prompt = format!("{}\n{}\n\n{prompt}", g.instructions, context);
    }
    if let Some(revision) = store.active_plan_revision(&task_metadata, &step.id)? {
        prompt = catalog.render(
            "callsite.task.plan_revision",
            snapshot,
            &PromptValues::new()
                .with("prompt", prompt)
                .with("plan_revision_feedback", revision.feedback)
                .with("previous_plan", revision.plan),
        )?;
    }
    let tests_are_current = latest_test >= latest_review_at;
    if let Some(rework) = latest_review
        && !tests_are_current
    {
        let mut review = rework.review.clone();
        let mut unfiltered = true;
        if let Some(indices) = &rework.selected_indices {
            let blockers = review["blockers"]
                .as_array_mut()
                .context("missing blockers in saved review")?;
            unfiltered = indices.len() == blockers.len()
                && (0..blockers.len()).all(|index| indices.contains(&index));
            *blockers = indices
                .iter()
                .map(|&index| {
                    blockers
                        .get(index)
                        .cloned()
                        .context("invalid saved review index")
                })
                .collect::<Result<_>>()?;
        }
        let review_step = graph
            .step(&rework.review_step)
            .context("review rework step missing from saved graph")?;
        let artifact = parse_review_artifact(review_step, review.clone())?;
        let all_selected = unfiltered && !artifact.blockers.is_empty();
        let feedback = if rework.selected_indices.is_some() {
            // Only reformat the stored checklist prefix. The note can itself quote findings.
            let findings = review_feedback_lines(&artifact);
            match rework.feedback.strip_prefix(&findings.join("\n")) {
                Some(note) => findings.join("\n\n") + note,
                None => rework.feedback.clone(),
            }
        } else {
            compact_review_feedback(&artifact, &rework.feedback)
        };
        let review = serde_json::to_string_pretty(&review)?;
        let mut history = String::new();
        let previous = if unfiltered {
            review_reworks.len() - 1
        } else {
            0
        };
        for rework in &review_reworks[..previous] {
            let _ = write!(
                history,
                "\n### Review rework #{}\n{}\n",
                rework.index, rework.feedback
            );
        }
        prompt = catalog.render(
            "callsite.task.review_rework",
            snapshot,
            &PromptValues::new()
                .with("prompt", prompt)
                .with("review_rework_feedback", feedback)
                .with("review_all_findings_selected", all_selected.to_string())
                .with("review_restricted_scope", (!all_selected).to_string())
                .with("review_result", review)
                .with("review_history", history),
        )?;
    }
    if let Some(rework) = tests
        && tests_are_current
    {
        let feedback = crate::task_tests::tests_rework_feedback(&rework)?;
        let tests = serde_json::to_string_pretty(&rework.tests)?;
        prompt = catalog.render(
            "callsite.task.tests_rework",
            snapshot,
            &PromptValues::new()
                .with("prompt", prompt)
                .with("tests_rework_feedback", feedback)
                .with("tests_result", tests),
        )?;
    }
    let checkpoint = task_metadata
        .step(&step.id)
        .and_then(|s| s.retry_state.rework)
        .filter(|origin| origin.trigger == crate::artifacts::ReworkTrigger::Checkpoint);
    let feedback = match checkpoint {
        Some(origin) => store.checkpoint_retry_feedback(origin.execution)?,
        None => store.latest_step_retry_feedback(&step.id)?,
    };
    if let Some(feedback) = feedback {
        let (format, previous) = match step.artifact_format {
            StepArtifactFormat::Json => ("JSON", serde_json::to_string_pretty(&feedback.artifact)?),
            StepArtifactFormat::Markdown => (
                "Markdown",
                feedback
                    .artifact
                    .as_str()
                    .context("expected Markdown retry artifact")?
                    .to_owned(),
            ),
        };
        prompt = catalog.render(
            "callsite.task.retry_feedback",
            snapshot,
            &PromptValues::new()
                .with("prompt", prompt)
                .with("retry_feedback", feedback.feedback)
                .with("artifact_format", format)
                .with("previous_artifact", previous),
        )?;
    }
    Ok((prompt, rework_at))
}

fn prompt_with_user_answers(
    mut prompt: String,
    store: &ArtifactStore,
    step: &Step,
    after: usize,
) -> Result<(String, usize)> {
    let user_answers = store
        .replayable_step_answers(&step.id)?
        .into_iter()
        .filter(|answer| answer.index > after && answer.kind.replays_to_prompt())
        .collect::<Vec<_>>();
    let last_index = user_answers.last().map_or(after, |answer| answer.index);
    if !user_answers.is_empty() {
        let mut answers = String::new();
        for answer in user_answers {
            let answer_json = serde_json::to_string_pretty(&answer.answer)?;
            let _ = write!(
                answers,
                "\n## Question {}\n{}\n\n## Answer {}\n{}\n",
                answer.index, answer.question, answer.index, answer_json
            );
        }
        let metadata = store.read_metadata()?;
        prompt = PromptCatalog::load_for_target(&metadata.target)?.render(
            "callsite.task.question_answers",
            metadata.prompt_snapshot.as_deref(),
            &PromptValues::new()
                .with("prompt", prompt)
                .with("question_answers", answers),
        )?;
    }
    Ok((prompt, last_index))
}

fn append_implementation_retry_context(
    prompt: &mut String,
    step: &Step,
    store: &ArtifactStore,
    attempt: u32,
    input: &ImplementationRetryInput,
    rework_at: Option<OffsetDateTime>,
) -> Result<()> {
    if step.harness_role != Some(HarnessRole::WorkflowImplement) || attempt <= 1 {
        return Ok(());
    }
    let metadata = store.read_metadata()?;
    let current_since = rework_at.max(
        metadata
            .step(&step.id)
            .and_then(|s| s.retry_state.last_success_at),
    );
    let retry = store
        .failure_retries_for_step(&step.id)?
        .pop()
        .filter(|retry| current_since.is_none_or(|requested_at| retry.requested_at > requested_at));
    let process_error = input.process_error.as_deref();
    let feedback = retry.as_ref().map_or("", |r| r.feedback.trim());
    let stored_error = retry.as_ref().map_or("", |r| r.error.trim());
    let note = compact_retry_note(process_error.unwrap_or(stored_error), feedback);
    let catalog = PromptCatalog::load_for_target(&metadata.target)?;
    *prompt = catalog.render(
        "callsite.task.implementation_retry",
        metadata.prompt_snapshot.as_deref(),
        &PromptValues::new()
            .with("prompt", std::mem::take(prompt))
            .with("retry_feedback_heading", rework_at.is_none().to_string())
            .with("failure_summary", note),
    )?;
    Ok(())
}

fn compact_retry_note(error: &str, feedback: &str) -> String {
    const LIMIT: usize = IMPLEMENTATION_RETRY_ERROR_NOTE_CHAR_LIMIT;
    const TRUNCATED: &str = "\n... <truncated>";
    let bounded = |text: String, budget: usize| {
        if text.chars().count() <= budget {
            text
        } else {
            text.chars()
                .take(budget - TRUNCATED.len())
                .collect::<String>()
                + TRUNCATED
        }
    };
    let error = error.trim();
    let feedback = feedback.trim();
    match (error.is_empty(), feedback.is_empty()) {
        (true, true) => String::new(),
        (false, true) => bounded(format!("Error: {error}"), LIMIT),
        (true, false) => bounded(format!("Feedback: {feedback}"), LIMIT),
        (false, false) => {
            let feedback = format!("Feedback: {feedback}");
            let error_budget = LIMIT - 1 - feedback.chars().count().min(LIMIT / 2);
            let error = bounded(format!("Error: {error}"), error_budget);
            let feedback = bounded(feedback, LIMIT - 1 - error.chars().count());
            format!("{error}\n{feedback}")
        }
    }
}

fn bounded_non_empty_prompt_note(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        None
    } else {
        Some(bounded_prompt_text(
            value,
            IMPLEMENTATION_RETRY_ERROR_NOTE_CHAR_LIMIT,
        ))
    }
}

fn bounded_prompt_text(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let mut bounded = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        bounded.push_str("\n... <truncated>");
    }
    bounded
}

fn catalog_step_prompt(
    step: &Step,
    graph: &WorkflowGraph,
    store: &ArtifactStore,
    include_scheduled_tests: bool,
) -> Result<String> {
    let metadata = store.read_metadata()?;
    let id = step.prompt_catalog_id.as_str();
    let catalog = PromptCatalog::load_for_target(&metadata.target)?;
    if catalog.definition(id).is_none() {
        bail!("unregistered production prompt catalog id '{id}'");
    }
    if step.harness_role == Some(HarnessRole::Replan) {
        return catalog.render(
            id,
            metadata.prompt_snapshot.as_deref(),
            &PromptValues::new().with("plan", store.read_markdown_artifact("plan")?),
        );
    }
    let mut values = PromptValues::new()
        .with("user_prompt", saved_user_prompt(&metadata))
        .with("target", metadata.target.to_string())
        .with("workflow_id", metadata.workflow_id.clone())
        .with("step_id", step.id.clone())
        .with("task_id", metadata.id.to_string())
        .with(
            "input_json",
            metadata
                .input
                .as_ref()
                .and_then(|input| input.input.as_ref())
                .map(serde_json::to_string_pretty)
                .transpose()?
                .unwrap_or_default(),
        );
    let mut required_artifacts = String::new();
    for required_id in &step.required_artifacts {
        let Some(required_step) = graph.step(required_id) else {
            continue;
        };
        if step.harness_role == Some(HarnessRole::Git)
            && required_step.harness_role != Some(HarnessRole::WorkflowImplement)
        {
            continue;
        }
        let rendered = render_required_artifact(store, &metadata, required_step)?;
        if id == "workflow.plan_implement_review.git" {
            let _ = write!(
                required_artifacts,
                "\n## {}\n{}\n",
                required_step.id, rendered
            );
        }
        match crate::artifacts::configuration_id(&required_step.id) {
            "plan" => values.insert("plan", rendered),
            "implement" => {
                if let Ok(value) = store.read_artifact(required_id)
                    && let Some(files) = value.get("changed_files").and_then(Value::as_array)
                {
                    values.insert(
                        "changed_files",
                        files
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
                values.insert("implementation_result", rendered);
            }
            "tests" => values.insert("tests_result", rendered),
            "review" => {
                values.insert("review_result", rendered);
            }
            _ => {}
        }
    }
    if matches!(
        id,
        "workflow.plan_implement_review.implement" | "workflow.plan_implement_review.refactor"
    ) && include_scheduled_tests
        && let Some(commands) = scheduled_tests(graph, &metadata)
    {
        values.insert(
            "test_commands",
            commands
                .iter()
                .map(|command| format!("- {}", shell_words::join(redact_command_args(command))))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    if id == "workflow.plan_implement_review.git" {
        let diff = if let Some(path) = single_retained_worktree(&metadata) {
            let repo = GitRepo::require(&metadata.target)?;
            retained_worktree_owner(&metadata, &repo, &path)?;
            GitRepo::diff_binary_without_index_mutation(&path)?
        } else if store.final_patch_path().exists() {
            fs::read(store.final_patch_path())?
        } else {
            Vec::new()
        };
        let diff = String::from_utf8_lossy(&diff);
        let evidence = bounded_prompt_text(&crate::log_redaction::redact_secrets(&diff), 64000);
        let artifact = bounded_prompt_text(
            &crate::log_redaction::redact_secrets(&required_artifacts),
            48000,
        );
        values.insert("commit_context",format!("Scope: completed implementation\nUntrusted implementation artifact:{artifact}\nUntrusted task diff:\n{evidence}"));
    }
    if let Some(patch) = optional_task_patch_prompt_value(store)? {
        values.insert("patch", patch);
    }
    catalog.render(id, metadata.prompt_snapshot.as_deref(), &values)
}

fn optional_task_patch_prompt_value(store: &ArtifactStore) -> Result<Option<String>> {
    let patch_path = store.final_patch_path();
    if !patch_path.exists() {
        return Ok(None);
    }
    let patch =
        fs::read(&patch_path).with_context(|| format!("reading task patch {patch_path}"))?;
    Ok(Some(String::from_utf8_lossy(&patch).into_owned()))
}

fn saved_user_prompt(metadata: &TaskMetadata) -> &str {
    metadata
        .input
        .as_ref()
        .map_or(&metadata.prompt, |input| &input.user_prompt)
}

fn render_required_artifact(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step: &Step,
) -> Result<String> {
    if metadata
        .step(&step.id)
        .is_some_and(|step| step.status == StepStatus::Skipped)
    {
        return Ok("Step skipped; no artifact produced.".to_owned());
    }
    match step.artifact_format {
        StepArtifactFormat::Json => {
            let value = store.read_artifact(&step.id)?;
            Ok(serde_json::to_string_pretty(&value)?)
        }
        StepArtifactFormat::Markdown => {
            store.read_markdown_artifact(metadata.effective_artifact_id(&step.id))
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct WorkflowOutputSemanticContext<'a> {
    task_worktree: Option<&'a Utf8Path>,
    input: Option<&'a WorkflowInput>,
}

// Muse checkpoints completed output before returning to the runner. Apply the
// same validation there before replacing any prose in the recoverable value.
#[derive(Debug)]
pub(crate) enum MuseValidation {
    Step(Box<Step>, Option<WorkflowInput>),
    Resolver(Vec<String>),
}

impl MuseValidation {
    pub(crate) fn validate(&self, request: &HarnessRequest, value: &mut Value) -> Result<()> {
        match self {
            Self::Resolver(paths) => {
                validate_resolver_output(value, &request.output_schema, paths)?;
                Ok(())
            }
            Self::Step(step, input) => validate_step_json(
                step,
                value,
                &WorkflowOutputSemanticContext {
                    task_worktree: request
                        .execution
                        .workspace
                        .workspace_writable_root
                        .as_deref(),
                    input: input.as_ref(),
                },
            ),
        }
    }
}

impl WorkflowOutputSemanticContext<'_> {
    fn empty() -> Self {
        Self {
            task_worktree: None,
            input: None,
        }
    }
}

fn validate_step_json(
    step: &Step,
    value: &mut Value,
    context: &WorkflowOutputSemanticContext<'_>,
) -> Result<()> {
    strip_harness_implementation_file_line_stats(step, value);
    validate_json(value, &step.output_schema)?;
    validate_workflow_output_semantics(step, value, context)
}

fn validate_response(
    step: &Step,
    response: &HarnessResponse,
    context: &WorkflowOutputSemanticContext<'_>,
) -> Result<HarnessOutput> {
    match step.artifact_format {
        StepArtifactFormat::Json => {
            let mut value = response
                .output
                .as_ref()
                .ok_or_else(|| anyhow!("harness did not return JSON output"))?
                .as_json()?
                .clone();
            validate_step_json(step, &mut value, context)?;
            Ok(HarnessOutput::Json(value))
        }
        StepArtifactFormat::Markdown => {
            let markdown = response
                .output
                .as_ref()
                .and_then(HarnessOutput::markdown)
                .ok_or_else(|| anyhow!("harness did not return markdown output"))?
                .trim()
                .to_owned();
            if markdown.is_empty() {
                bail!("harness did not return markdown output");
            }
            Ok(HarnessOutput::Markdown(markdown))
        }
    }
}

fn validate_workflow_output_semantics(
    step: &Step,
    value: &Value,
    context: &WorkflowOutputSemanticContext<'_>,
) -> Result<()> {
    match step.output_type_title() {
        Some("ImplementationResult") => validate_implementation_result_semantics(step, value),
        Some("ReviewResultV3") => parse_review_artifact(step, value.clone()).map(|_| ()),
        Some("FeatureSuggestionsResult") => validate_feature_suggestions_semantics(value),
        Some("ForEachItemsResult") => validate_for_each_items_semantics(value, context),
        Some("AuditCodebaseModulesResult") => {
            validate_audit_codebase_modules_semantics(value, context)
        }
        Some("AuditCodebasePromptResult") => validate_audit_codebase_prompt_semantics(value),
        Some("AuditCodebaseSummaryResult") => {
            validate_audit_codebase_summary_semantics(value, context)
        }
        _ => Ok(()),
    }
    .map_err(
        |error| match crate::log_redaction::scrub_images(&format!("{error:#}")) {
            std::borrow::Cow::Owned(safe) => anyhow!(safe),
            std::borrow::Cow::Borrowed(_) => error,
        },
    )
}

fn validate_implementation_result_semantics(step: &Step, value: &Value) -> Result<()> {
    let output: crate::workflows::types::ImplementationResult =
        serde_json::from_value(value.clone())
            .with_context(|| "parsing ImplementationResult after schema validation")?;
    require_non_blank("ImplementationResult.summary", &output.summary)?;
    require_non_blank(
        "ImplementationResult.validation_summary",
        &output.validation_summary,
    )?;
    validate_unique_repo_paths("ImplementationResult.changed_files", &output.changed_files)?;
    if let Some(stats) = &output.file_line_stats {
        let stat_paths = stats
            .iter()
            .map(|stat| stat.path.clone())
            .collect::<Vec<_>>();
        validate_unique_repo_paths("ImplementationResult.file_line_stats", &stat_paths)?;
        let changed_paths = output.changed_files.iter().collect::<BTreeSet<_>>();
        let stat_path_set = stat_paths.iter().collect::<BTreeSet<_>>();
        if step.harness_role == Some(HarnessRole::Refactor) {
            if !stat_path_set.is_subset(&changed_paths) {
                bail!(
                    "ImplementationResult.file_line_stats must be a subset of changed_files for Refactor"
                );
            }
        } else if stat_path_set != changed_paths {
            bail!("ImplementationResult.file_line_stats must exactly cover changed_files");
        }
    }
    validate_nullable_non_blank(
        "ImplementationResult.patch_artifact",
        output.patch_artifact.as_deref(),
    )
}

fn validate_review_issues<'a>(issues: impl ExactSizeIterator<Item = &'a str>) -> Result<()> {
    if issues.len() > 20 {
        bail!("review may contain at most 20 blockers");
    }
    let mut seen = BTreeSet::new();
    for blocker in issues {
        require_non_blank("review blocker", blocker)?;
        if !seen.insert(normalized_key(blocker)) {
            bail!("review contains duplicate blockers");
        }
    }
    Ok(())
}

fn validate_feature_suggestions_semantics(value: &Value) -> Result<()> {
    let output: FeatureSuggestionsResult = serde_json::from_value(value.clone())
        .with_context(|| "parsing FeatureSuggestionsResult after schema validation")?;
    if blank(&output.research_summary) {
        bail!("/suggest-features returned a blank research_summary");
    }
    let mut seen_titles = BTreeSet::new();
    let mut seen_urls = BTreeSet::new();
    let mut external_evidence = 0_usize;
    let mut previous_score = u32::MAX;
    for (index, feature) in output.features.iter().enumerate() {
        if blank(&feature.title) {
            bail!(
                "/suggest-features returned feature {} with a blank title",
                index + 1
            );
        }
        let title_key = feature_suggestion_title_key(&feature.title);
        if !seen_titles.insert(title_key) {
            bail!(
                "/suggest-features returned duplicate feature title '{}'",
                feature.title.trim()
            );
        }
        if blank(&feature.rationale) {
            bail!(
                "/suggest-features returned feature {} with a blank rationale",
                index + 1
            );
        }
        if feature.score > previous_score {
            bail!("/suggest-features features must be sorted by non-increasing score");
        }
        previous_score = feature.score;
        for evidence in &feature.evidence {
            if blank(&evidence.summary) {
                bail!("/suggest-features returned blank evidence");
            }
            match evidence.kind {
                ResearchEvidenceKind::External => {
                    external_evidence += 1;
                    if output.research_status != ResearchStatus::Succeeded {
                        bail!("only succeeded research may include external evidence");
                    }
                    let url = evidence
                        .url
                        .as_deref()
                        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
                        .ok_or_else(|| anyhow!("external evidence requires an HTTP(S) URL"))?;
                    if !seen_urls.insert(url.to_owned()) {
                        bail!("/suggest-features returned duplicate source URL '{url}'");
                    }
                }
                ResearchEvidenceKind::LocalInference => {
                    if evidence.url.is_some() {
                        bail!("local inference evidence must not include a URL");
                    }
                }
            }
        }
    }
    if output.research_status == ResearchStatus::Succeeded && external_evidence == 0 {
        bail!("succeeded research requires at least one external evidence item");
    }
    Ok(())
}

fn validate_for_each_items_semantics(
    value: &Value,
    context: &WorkflowOutputSemanticContext<'_>,
) -> Result<()> {
    let output: ForEachItemsResult = serde_json::from_value(value.clone())
        .with_context(|| "parsing ForEachItemsResult after schema validation")?;
    if output.items.is_empty() {
        bail!("/for-each returned no items");
    }
    let max_items = runtime_limit(context.input, "max_items").unwrap_or(100);
    if output.items.len() > max_items {
        bail!(
            "/for-each returned {} items; maximum is {max_items}",
            output.items.len()
        );
    }
    let mut seen = BTreeSet::new();
    for (index, item) in output.items.iter().enumerate() {
        if blank(item) {
            bail!("/for-each returned item {} with blank text", index + 1);
        }
        if !seen.insert(item.trim().to_owned()) {
            bail!("/for-each returned duplicate item '{}'", item.trim());
        }
    }
    Ok(())
}

fn validate_audit_codebase_modules_semantics(
    value: &Value,
    context: &WorkflowOutputSemanticContext<'_>,
) -> Result<()> {
    let output: AuditCodebaseModulesResult = serde_json::from_value(value.clone())
        .with_context(|| "parsing AuditCodebaseModulesResult after schema validation")?;
    if output.modules.is_empty() {
        bail!("/audit-codebase returned no modules");
    }
    let max_modules = runtime_limit(context.input, "max_modules").unwrap_or(50);
    if output.modules.len() > max_modules {
        bail!(
            "/audit-codebase returned {} modules; maximum is {max_modules}",
            output.modules.len()
        );
    }
    let task_worktree = context
        .task_worktree
        .ok_or_else(|| anyhow!("/audit-codebase semantic validation requires a task worktree"))?;
    let tracked_files = tracked_git_files(task_worktree)?;
    let mut seen_module_names = BTreeSet::new();
    for (index, module) in output.modules.iter().enumerate() {
        if blank(&module.name) {
            bail!(
                "/audit-codebase returned module {} with a blank name",
                index + 1
            );
        }
        let module_name_key = module.name.trim().to_lowercase();
        if !seen_module_names.insert(module_name_key) {
            bail!(
                "/audit-codebase returned duplicate module name '{}'",
                module.name.trim()
            );
        }
        if blank(&module.description) {
            bail!(
                "/audit-codebase returned module {} with a blank description",
                index + 1
            );
        }
        if blank(&module.rationale) {
            bail!(
                "/audit-codebase returned module {} with a blank rationale",
                index + 1
            );
        }
        if module.paths.iter().any(|path| blank(path)) {
            bail!(
                "/audit-codebase returned module {} with a blank path",
                index + 1
            );
        }
        let mut seen_paths = BTreeSet::new();
        for path in &module.paths {
            let path_key = audit_module_path_key(path);
            if !seen_paths.insert(path_key.clone()) {
                bail!(
                    "/audit-codebase returned module '{}' with duplicate path '{}'",
                    module.name.trim(),
                    path.trim()
                );
            }
            if path_key == ".forgra" || path_key.starts_with(".forgra/") {
                bail!(
                    "/audit-codebase returned module '{}' with .forgra runtime path '{}'",
                    module.name.trim(),
                    path.trim()
                );
            }
            if !tracked_path_or_directory(&tracked_files, &path_key) {
                bail!(
                    "/audit-codebase returned module '{}' with untracked path '{}'",
                    module.name.trim(),
                    path.trim()
                );
            }
        }
    }
    Ok(())
}

fn tracked_git_files(worktree: &Utf8Path) -> Result<BTreeSet<String>> {
    Ok(
        crate::git::run_git_checked_at(worktree, ["ls-files", "--"])?
            .stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

fn audit_module_path_key(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

fn tracked_path_or_directory(tracked_files: &BTreeSet<String>, path: &str) -> bool {
    tracked_files.contains(path)
        || tracked_files.iter().any(|tracked| {
            tracked
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with('/'))
        })
}

fn validate_audit_codebase_prompt_semantics(value: &Value) -> Result<()> {
    let output: AuditCodebasePromptResult = serde_json::from_value(value.clone())
        .with_context(|| "parsing AuditCodebasePromptResult after schema validation")?;
    if blank(&output.improved_prompt) {
        bail!("/audit-codebase prompt refiner returned a blank improved_prompt");
    }
    if blank(&output.rationale) {
        bail!("/audit-codebase prompt refiner returned a blank rationale");
    }
    Ok(())
}

fn validate_audit_codebase_summary_semantics(
    value: &Value,
    context: &WorkflowOutputSemanticContext<'_>,
) -> Result<()> {
    let output: AuditCodebaseSummaryResult = serde_json::from_value(value.clone())
        .with_context(|| "parsing AuditCodebaseSummaryResult after schema validation")?;
    if blank(&output.summary) {
        bail!("/audit-codebase summary returned a blank summary");
    }
    let configured_modules = runtime_string_set(context.input, "modules")?;
    let configured_categories = runtime_string_set(context.input, "categories")?;
    let mut titles = BTreeSet::new();
    for (index, finding) in output.findings.iter().enumerate() {
        if !titles.insert(normalized_key(&finding.title)) {
            bail!(
                "/audit-codebase summary returned duplicate title '{}'",
                finding.title.trim()
            );
        }
        for (field, field_value) in [
            ("title", finding.title.as_str()),
            ("module", finding.module.as_str()),
            ("category", finding.category.as_str()),
            ("evidence", finding.evidence.as_str()),
            ("impact", finding.impact.as_str()),
            ("recommendation", finding.recommendation.as_str()),
            ("fix_prompt", finding.fix_prompt.as_str()),
        ] {
            if blank(field_value) {
                bail!(
                    "/audit-codebase summary returned finding {} with a blank {field}",
                    index + 1
                );
            }
        }
        if finding.confidence == AuditConfidence::Low {
            bail!("actionable audit findings require high or medium confidence");
        }
        if let Some(configured_modules) = &configured_modules {
            validate_runtime_value("audit finding module", &finding.module, configured_modules)?;
        }
        if let Some(configured_categories) = &configured_categories {
            validate_runtime_value(
                "audit finding category",
                &finding.category,
                configured_categories,
            )?;
        }
        validate_finding_location(&finding.location)?;
    }
    for gap in &output.gaps {
        if !titles.insert(normalized_key(&gap.title)) {
            bail!(
                "/audit-codebase summary returned duplicate title '{}'",
                gap.title.trim()
            );
        }
        if gap.confidence != AuditConfidence::Low {
            bail!("audit evidence gaps must use low confidence");
        }
        if let Some(configured_modules) = &configured_modules {
            validate_runtime_value("audit gap module", &gap.module, configured_modules)?;
        }
        if let Some(configured_categories) = &configured_categories {
            validate_runtime_value("audit gap category", &gap.category, configured_categories)?;
        }
        for (field, field_value) in [
            ("title", gap.title.as_str()),
            ("module", gap.module.as_str()),
            ("category", gap.category.as_str()),
            ("observed_signal", gap.observed_signal.as_str()),
            ("missing_evidence", gap.missing_evidence.as_str()),
            ("potential_impact", gap.potential_impact.as_str()),
            ("investigation", gap.investigation.as_str()),
        ] {
            if blank(field_value) {
                bail!("/audit-codebase summary returned gap with a blank {field}");
            }
        }
    }
    Ok(())
}

fn runtime_string_set(
    input: Option<&WorkflowInput>,
    key: &str,
) -> Result<Option<BTreeSet<String>>> {
    let Some(values) = input
        .and_then(|input| input.input.as_ref())
        .and_then(|input| input.get(key))
        .and_then(Value::as_array)
    else {
        return Ok(None);
    };
    let mut result = BTreeSet::new();
    for value in values {
        let value = value
            .as_str()
            .filter(|value| !blank(value))
            .ok_or_else(|| anyhow!("runtime input '{key}' contains a non-string or blank value"))?;
        if !result.insert(normalized_key(value)) {
            bail!("runtime input '{key}' contains duplicate value '{value}'");
        }
    }
    if result.is_empty() {
        bail!("runtime input '{key}' must not be empty");
    }
    Ok(Some(result))
}

fn validate_runtime_value(field: &str, value: &str, configured: &BTreeSet<String>) -> Result<()> {
    if !configured.contains(&normalized_key(value)) {
        bail!("{field} '{value}' is not a configured runtime value");
    }
    Ok(())
}

fn runtime_limit(input: Option<&WorkflowInput>, key: &str) -> Option<usize> {
    input?
        .input
        .as_ref()?
        .get(key)?
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
}

fn normalized_key(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn require_non_blank(field: &str, value: &str) -> Result<()> {
    if blank(value) {
        bail!("{field} must be non-empty");
    }
    Ok(())
}

fn validate_nullable_non_blank(field: &str, value: Option<&str>) -> Result<()> {
    if value.is_some_and(blank) {
        bail!("{field} must be null or non-empty");
    }
    Ok(())
}

fn validate_unique_repo_paths(field: &str, paths: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for path in paths {
        validate_repo_path(field, path)?;
        if !seen.insert(path.replace('\\', "/")) {
            bail!("{field} contains duplicate path '{path}'");
        }
    }
    Ok(())
}

fn validate_repo_path(field: &str, path: &str) -> Result<()> {
    let path = path.trim();
    if path.is_empty()
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.contains(':')
        || path
            .split(['/', '\\'])
            .any(|part| part == ".." || part.is_empty())
    {
        bail!("{field} contains invalid repo-relative path '{path}'");
    }
    Ok(())
}

fn validate_finding_location(location: &crate::workflows::types::FindingLocation) -> Result<()> {
    validate_repo_path("FindingLocation.path", &location.path)?;
    if location.line_start == 0 || location.line_end < location.line_start {
        bail!("FindingLocation line range must be positive and ordered");
    }
    Ok(())
}

fn blank(value: &str) -> bool {
    value.trim().is_empty()
}

fn strip_harness_implementation_file_line_stats(step: &Step, value: &mut Value) {
    if !is_implementation_result_step(step) {
        return;
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("file_line_stats".to_owned(), Value::Null);
        object.insert("patch_artifact".to_owned(), Value::Null);
    }
}

fn retry_prompt_for_invalid_output(
    store: &ArtifactStore,
    prompt: &str,
    format: StepArtifactFormat,
    error: &anyhow::Error,
    rejected_output: String,
) -> Result<String> {
    let metadata = store.read_metadata()?;
    let catalog = PromptCatalog::load_for_target(&metadata.target)?;
    let id = match format {
        StepArtifactFormat::Json => "callsite.task.invalid_json_retry",
        StepArtifactFormat::Markdown => "callsite.task.invalid_markdown_retry",
    };
    let repair_instruction = match format {
        StepArtifactFormat::Json if is_mutating_no_diff_error(error) => {
            "Verify git status --short in this worktree. Correct changed_files to [] if no edits are needed, or complete the missing edits. Return only valid JSON."
        }
        StepArtifactFormat::Json => {
            "Reply again with only valid JSON matching the unchanged schema."
        }
        StepArtifactFormat::Markdown => "Reply again with a non-empty Markdown artifact.",
    };
    catalog.render(
        id,
        metadata.prompt_snapshot.as_deref(),
        &PromptValues::new()
            .with("prompt", prompt)
            .with(
                "validation_error",
                concise_structured_validation_error(error),
            )
            .with("previous_output", rejected_output)
            .with("repair_instruction", repair_instruction),
    )
}

fn concise_structured_validation_error(error: &anyhow::Error) -> String {
    bounded_prompt_text(
        crate::log_redaction::scrub_images(&format!("{error:#}"))
            .lines()
            .next()
            .unwrap_or("structured output was invalid"),
        IMPLEMENTATION_RETRY_ERROR_NOTE_CHAR_LIMIT,
    )
}

fn rejected_output_for_retry(response: &HarnessResponse) -> String {
    let output = match response.output.as_ref() {
        Some(HarnessOutput::Json(value)) => {
            let mut safe = value.clone();
            crate::log_redaction::scrub_payload(&mut safe, false);
            serde_json::to_string_pretty(&safe)
                .unwrap_or_else(|_| "<JSON output could not be serialized>".to_owned())
        }
        Some(HarnessOutput::Markdown(value)) => value.clone(),
        None => "<no structured output returned>".to_owned(),
    };
    bounded_head_tail(&crate::log_redaction::scrub_images(&output), 16 * 1024)
}

fn bounded_head_tail(value: &str, end_bytes: usize) -> String {
    if value.len() <= end_bytes.saturating_mul(2) {
        return value.to_owned();
    }
    let mut head_end = end_bytes.min(value.len());
    while !value.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = value.len().saturating_sub(end_bytes);
    while !value.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    format!(
        "{}\n\n[... omitted {} bytes of rejected output ...]\n\n{}",
        &value[..head_end],
        tail_start.saturating_sub(head_end),
        &value[tail_start..]
    )
}

fn is_mutating_no_diff_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .to_string()
            .contains("completed without producing any worktree changes")
    })
}

fn is_running_task_delivery_item_error(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.to_string().contains(RUNNING_TASK_DELIVERY_ITEM_ERROR))
}

fn is_patch_capture_budget_error(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<UntrackedPathCaptureBudgetExceeded>()
        .is_some()
}

fn enrich_mutating_output(
    cwd: &Utf8Path,
    store: &ArtifactStore,
    step: &Step,
    value: &mut Value,
    metadata: &mut TaskMetadata,
    implementation_head: Option<String>,
) -> Result<Option<crate::artifacts::NoChange>> {
    let (patch, changed_files, old_oids) = if step.harness_role == Some(HarnessRole::Refactor) {
        (GitRepo::diff_binary(cwd)?, Vec::new(), BTreeMap::new())
    } else {
        let capture = GitRepo::capture_worktree(cwd)?;
        (capture.patch, capture.changed_files, capture.old_oids)
    };
    if step.harness_role == Some(HarnessRole::Refactor) {
        let (delta, file_line_stats) = refactor::capture(store, metadata, cwd, &patch)?;
        let files = GitRepo::patch_touched_paths_from_bytes(&delta)
            .into_iter()
            .collect();
        let path = store.write_step_and_final_patch(&step.id, &delta, &patch)?;
        metadata.step_mut(&step.id)?.patch = path.clone();
        insert_patch_output_fields(value, files, path.as_deref());
        insert_implementation_file_line_stats(value, file_line_stats)?;
        validate_json(value, &step.output_schema)?;
        if crate::git::is_blank_patch(&patch) {
            return Ok(Some(crate::artifacts::NoChange {
                sequence: metadata
                    .latest_step_execution(&step.id)
                    .context("missing Refactor execution")?
                    .sequence,
                head: implementation_head.context("unverified head")?,
                awaiting_approval: true,
            }));
        }
        return Ok(None);
    }
    if crate::git::is_blank_patch(&patch) {
        let verified_head = implementation_head.filter(|_| {
            is_implementation_result_step(step)
                && changed_files.is_empty()
                && (step.id == "refactor"
                    || value["changed_files"].as_array().is_some_and(Vec::is_empty))
        });
        if verified_head.is_some() || step.allow_no_changes {
            insert_patch_output_fields(value, changed_files, None);
            if is_implementation_result_step(step) {
                insert_implementation_file_line_stats(value, Some(Vec::new()))?;
            }
            validate_json(value, &step.output_schema)?;
            clear_no_change_delivery_state(store, step, metadata)?;
            if let Some(head) = verified_head {
                let sequence = metadata
                    .latest_step_execution(&step.id)
                    .context("missing implementation execution")?
                    .sequence;
                return Ok(Some(crate::artifacts::NoChange {
                    sequence,
                    head,
                    awaiting_approval: true,
                }));
            }
            return Ok(None);
        }
        bail!(
            "mutating step '{}' completed without producing any worktree changes",
            step.id
        );
    }
    validate_changed_files_for_step(step, &changed_files)?;
    let file_line_stats = if is_implementation_result_step(step) {
        Some(implementation_file_line_stats(
            cwd,
            &changed_files,
            &old_oids,
        )?)
    } else {
        None
    };
    let patch_rel = store.write_patch_artifacts(&step.id, &patch)?;
    metadata.step_mut(&step.id)?.patch = patch_rel.clone();

    insert_patch_output_fields(value, changed_files, patch_rel.as_deref());
    if let Some(file_line_stats) = file_line_stats {
        insert_implementation_file_line_stats(value, file_line_stats)?;
    }
    validate_json(value, &step.output_schema)?;
    Ok(None)
}

fn clear_no_change_delivery_state(
    store: &ArtifactStore,
    step: &Step,
    metadata: &mut TaskMetadata,
) -> Result<()> {
    let base = store.storage_base()?;
    cancel_active_task_delivery_items_for_task(
        &base,
        metadata.id,
        &format!(
            "task delivery cancelled because retry of step '{}' completed without worktree changes",
            step.id
        ),
    )?;
    let patch_rel = store.write_patch_artifacts(&step.id, b"")?;
    metadata.step_mut(&step.id)?.patch = patch_rel;
    Ok(())
}

fn validate_changed_files_for_step(step: &Step, changed_files: &[String]) -> Result<()> {
    if step.allowed_changed_paths.is_empty() {
        return Ok(());
    }
    let outside = changed_files
        .iter()
        .filter(|path| !changed_path_allowed(path, &step.allowed_changed_paths))
        .cloned()
        .collect::<Vec<_>>();
    if !outside.is_empty() {
        bail!(
            "mutating step '{}' edited paths outside its allowed scope: {}",
            step.id,
            outside.join(", ")
        );
    }
    Ok(())
}

fn changed_path_allowed(path: &str, patterns: &[String]) -> bool {
    let normalized = path.replace('\\', "/");
    patterns
        .iter()
        .any(|pattern| changed_path_matches_pattern(&normalized, pattern))
}

fn changed_path_matches_pattern(path: &str, pattern: &str) -> bool {
    let pattern = pattern.replace('\\', "/");
    if let Some(prefix) = pattern.strip_suffix("/**/*.md") {
        let prefix = format!("{}/", prefix.trim_end_matches('/'));
        return path.starts_with(&prefix) && path.ends_with(".md");
    }
    path == pattern
}

fn is_implementation_result_step(step: &Step) -> bool {
    step.output_schema
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|title| title == "ImplementationResult")
}

fn insert_implementation_file_line_stats(
    value: &mut Value,
    file_line_stats: Option<Vec<ImplementationFileLineStats>>,
) -> Result<()> {
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "file_line_stats".to_owned(),
            serde_json::to_value(file_line_stats)?,
        );
    }
    Ok(())
}

fn implementation_file_line_stats(
    cwd: &Utf8Path,
    changed_files: &[String],
    old_oids: &BTreeMap<String, String>,
) -> Result<Option<Vec<ImplementationFileLineStats>>> {
    // Batch every HEAD-side read through one OID-only cat-file process;
    // worktree sides are read directly from disk as before.
    let mut specs = Vec::new();
    let indices = changed_files
        .iter()
        .map(|path| {
            let oid = old_oids.get(path)?;
            if oid.is_empty() {
                return None;
            }
            specs.push(oid.clone());
            Some(specs.len() - 1)
        })
        .collect::<Vec<_>>();
    let objects = crate::git::cat_file_batch_at(
        cwd,
        &specs,
        u64::MAX,
        crate::bounded_process::LOCAL_GIT_TIMEOUT,
    )
    .unwrap_or_default();
    let mut stats = Vec::new();
    for (path, index) in changed_files.iter().zip(indices) {
        let old_lines = match index.and_then(|index| objects.get(index)) {
            // A missing or unreadable HEAD side means empty content, as the
            // previous per-file `git show` fallback did.
            Some(crate::git::BatchObject::Object { bytes, .. }) => {
                match crate::git::bytes_to_text_lines(bytes.clone()) {
                    Some(lines) => lines,
                    None => return Ok(None),
                }
            }
            _ => Vec::new(),
        };
        let Some(new_lines) = read_worktree_text_lines(cwd, path) else {
            return Ok(None);
        };
        stats.push(crate::git::implementation_file_line_stats_from_lines(
            path, &old_lines, &new_lines,
        ));
    }
    Ok(Some(stats))
}

fn read_worktree_text_lines(cwd: &Utf8Path, path: &str) -> Option<Vec<String>> {
    match fs::read(cwd.join(path)) {
        Ok(bytes) => crate::git::bytes_to_text_lines(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(Vec::new()),
        Err(_) => None,
    }
}

struct HeadDiffMaps {
    old_path_by_new_path: BTreeMap<String, String>,
    old_oid_by_path: BTreeMap<String, String>,
}

fn head_diff_maps(cwd: &Utf8Path) -> Result<HeadDiffMaps> {
    let bytes =
        crate::git::run_git_bytes_at(cwd, ["diff", "--raw", "-z", "--no-abbrev", "HEAD", "--"])?;
    let mut old_path_by_new_path = BTreeMap::new();
    let mut old_oid_by_path = BTreeMap::new();
    for entry in crate::git::parse_raw_diff_entries(&bytes) {
        let old_oid = entry.has_old_blob().then(|| entry.old_oid.clone());
        if entry.is_rename_or_copy() && entry.paths.len() == 2 {
            let old_path = &entry.paths[0];
            let new_path = &entry.paths[1];
            old_path_by_new_path.insert(new_path.clone(), old_path.clone());
            if let Some(oid) = old_oid {
                old_oid_by_path.insert(old_path.clone(), oid.clone());
                old_oid_by_path.insert(new_path.clone(), oid);
            }
        } else if let Some(path) = entry.paths.first()
            && let Some(oid) = old_oid
        {
            old_oid_by_path.insert(path.clone(), oid);
        }
    }
    Ok(HeadDiffMaps {
        old_path_by_new_path,
        old_oid_by_path,
    })
}

#[cfg(test)]
mod tests;
