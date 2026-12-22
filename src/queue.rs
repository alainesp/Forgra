use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use schemars::schema_for;
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{Duration as TimeDuration, OffsetDateTime};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, StepTaskMetadata, TaskDeliveryBranchMode, TaskDeliveryOptions, TaskGitCommit,
    TaskKind, TaskMetadata, TaskPullRequest, TaskStatus, forgra_root, quarantine_corrupt_json,
    read_execution_task_metadata_or_quarantine, read_json, remove_file_if_exists,
    task_metadata_path, tasks_root, utf8_path_buf, write_atomic_text, write_json,
};
use crate::codex_process_pool::CodexProcessPool;
use crate::codex_trust::{
    CodexTrustEvaluation, codex_trust_warning_is_obsolete, evaluate_codex_trust,
};
use crate::conflict_resolution_prompt::{
    ConflictResolutionPromptInput, ConflictTaskContext, conflict_resolution_prompt_values,
    task_conflict_context,
};
use crate::connectors::{
    TrackerItemSource, default_code_host, default_code_host_pr_mode, tracker_branch_name_for_task,
    tracker_pr_body_with_github_closing_issue,
};
use crate::git::{
    GitCommandOutput, GitRepo, GitStatusEntry, ReplayPatch, existing_task_process_cwd,
    mirrored_task_process_cwd, run_git_at, run_git_checked_at, run_git_raw_at,
};
use crate::github::{
    GitHubPrMode, GitHubRepo, GitHubTaskSource, SharedGitHubApi, UpsertGitHubPullRequest,
    create_or_update_pull_request, parse_github_remote_url, real_github_api,
};
use crate::harness_adapters::{
    HarnessAdapterMap, HarnessExecution, HarnessExecutionControl, HarnessExecutionOutput,
    HarnessExecutionWorkspace, HarnessRequest, HarnessUserQuestion,
};
use crate::harness_catalog::{HarnessCatalog, load_tui_model_catalog};
use crate::harness_config::{
    ForgraConfig, HarnessProfile, effective_profile_for_role, effective_profile_from_base,
    load_validated_forgra_config,
};
use crate::log_redaction::{redact_command_args, redact_secrets};
use crate::project_environment::{ProjectCommandEnvironment, resolve_project_environment};
use crate::prompt_catalog::{PromptCatalog, PromptSnapshot, PromptValues};
use crate::task_delivery::{
    DeliveryChannel, TaskDeliveryState, classify_task_delivery_for_metadata,
    delivery_queue_item_matches, final_patch_path_is_real, task_delivery_status_ready,
};
use crate::task_tests::{
    TestCommandProgress, TestRunOptions, prepare_queue_test_rework, run_test_commands,
};
use crate::workflows::types::{
    CommitMessage, ConflictBlockerKind, ConflictResolutionResult, FinalWorkflowResult,
    RunTestsResult, StepKind, TestCommandResult, ToolSpec, validate_conflict_resolution_contract,
};
use crate::workflows::types::{HarnessRole, PermissionPosture, StepArtifactFormat, StepMode};

pub const QUEUE_DIR: &str = "queue";
const LOGS_DIR: &str = "logs";
const ITEMS_DIR: &str = "items";
const RESOLVED_PATCHES_DIR: &str = "resolved_patches";
const STATE_FILE: &str = "state.json";
const DRAIN_LOCK_FILE: &str = "drain.lock";
const ENQUEUE_LOCK_FILE: &str = "enqueue.lock";
const DIFF_LIMIT: usize = 16_000;
const QUEUE_RESOLVER_STALE_HEAD_RETRIES: usize = 1;
const GIT_INDEX_LOCK_RETRIES: usize = 3;
const GIT_INDEX_LOCK_RETRY_DELAY: Duration = Duration::from_millis(100);
const TASK_DELIVERY_ENQUEUE_LOCK_POLL: Duration = Duration::from_millis(10);
const TASK_DELIVERY_ENQUEUE_LOCK_TIMEOUT: Duration = Duration::from_secs(10);
const PIDLESS_DRAIN_LOCK_STALE_AFTER_SECONDS: i64 = 60 * 60;
const AI_CONFLICT_RECOVERY_FAILED_ERROR: &str =
    "AI recovery failed; fix conflicts manually, stage conflicted files, then retry";
pub const RUNNING_TASK_DELIVERY_ITEM_ERROR: &str = "delivery queue item(s) are running";
const READONLY_WORKTREE_WARNING_FILE_PREFIX: &str = "readonly-worktree-warning-attempt";

fn queue_resolver_pool_step_id(item_id: Uuid) -> String {
    format!("queue_conflict_resolution_{item_id}")
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum QueueTestFailureClassification {
    Code,
    Infrastructure { reason: String },
}

fn classify_queue_test_failure(tests: &RunTestsResult) -> Option<QueueTestFailureClassification> {
    if tests.passed {
        return None;
    }
    for result in tests.commands.iter().filter(|result| !result.success) {
        if let Some(reason) = queue_test_infrastructure_failure_reason(result) {
            return Some(QueueTestFailureClassification::Infrastructure { reason });
        }
    }
    Some(QueueTestFailureClassification::Code)
}

fn queue_test_infrastructure_failure_reason(result: &TestCommandResult) -> Option<String> {
    let output = queue_test_failure_output(result);
    let output_lower = output.to_ascii_lowercase();
    if output_lower.contains("error: no such command") && output_lower.contains("nextest") {
        return Some(format!(
            "cargo subcommand 'nextest' is unavailable for queue test '{}'",
            queue_test_command_display(result)
        ));
    }
    if output_lower.contains("queue tests timed out after") {
        return Some(format!(
            "queue test '{}' timed out",
            queue_test_command_display(result)
        ));
    }
    if output_lower.contains("failed to launch queue test") {
        return Some(queue_test_failure_excerpt(
            result,
            "queue test command failed to launch",
        ));
    }
    if output_lower.contains("project environment setup") {
        return Some(queue_test_failure_excerpt(
            result,
            "project environment setup failed for queue tests",
        ));
    }
    if result.status_code.is_none() {
        return Some(queue_test_failure_excerpt(
            result,
            "queue test did not complete",
        ));
    }
    None
}

fn queue_test_failure_output(result: &TestCommandResult) -> String {
    let mut output = String::new();
    if !result.stderr.trim().is_empty() {
        output.push_str(result.stderr.trim());
    }
    if !result.stdout.trim().is_empty() {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(result.stdout.trim());
    }
    output
}

fn queue_test_command_display(result: &TestCommandResult) -> String {
    if result.command.is_empty() {
        "<unknown>".to_owned()
    } else {
        result.command.join(" ")
    }
}

fn queue_test_failure_excerpt(result: &TestCommandResult, fallback: &str) -> String {
    let output = queue_test_failure_output(result);
    let excerpt = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    if excerpt.is_empty() {
        fallback.to_owned()
    } else {
        excerpt
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum QueueItemStatus {
    Pending,
    Running,
    Succeeded,
    Reworked,
    Failed,
    Blocked,
    Conflict,
    ConfirmationRequired,
    WaitingForUser,
    Interrupted,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueDrainState {
    Completed,
    Runnable,
    Blocked,
}

impl QueueItemStatus {
    pub fn drain_state(self) -> QueueDrainState {
        match self {
            Self::Succeeded | Self::Reworked | Self::Cancelled => QueueDrainState::Completed,
            Self::Pending => QueueDrainState::Runnable,
            Self::Running
            | Self::Failed
            | Self::Blocked
            | Self::Conflict
            | Self::ConfirmationRequired
            | Self::WaitingForUser
            | Self::Interrupted => QueueDrainState::Blocked,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum QueuePhase {
    Queued,
    WaitingForConfirmation,
    WaitingForUser,
    RemoteSync,
    Fetch,
    FastForward,
    Rebase,
    CheckClean,
    RunningGit,
    Pushing,
    ApplyingPatch,
    ResolvingConflicts,
    Staging,
    GeneratingCommitMessage,
    Tests,
    Committing,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueueBlockedItem {
    pub id: Uuid,
    pub title: String,
    pub status: QueueItemStatus,
    pub phase: QueuePhase,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct QueueDrainReport {
    pub processed: usize,
    pub blocked: Option<QueueBlockedItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<QueueDrainBusy>,
    #[serde(rename = "reworked_task_ids")]
    pub reworked_task_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueueDrainBusy {
    pub lock_path: Utf8PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age: Option<String>,
    pub diagnostic: String,
}

impl QueueDrainBusy {
    pub fn status_text(&self) -> String {
        format!("queue already running: {}", self.diagnostic)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRecoveryReport {
    pub recovered: usize,
    pub busy: Option<QueueDrainBusy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum QueueTaskDeliveryDestination {
    CurrentBranch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        push: Option<bool>,
    },
    TaskBranch {
        push: bool,
    },
    PullRequest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_branch: Option<String>,
    },
}

impl QueueTaskDeliveryDestination {
    fn current_branch_default_push() -> Self {
        Self::CurrentBranch { push: None }
    }

    fn from_task_delivery_options(delivery: TaskDeliveryOptions) -> Self {
        let delivery = delivery.normalized();
        if delivery.pull_request {
            Self::PullRequest {
                branch: None,
                base_branch: None,
            }
        } else if delivery.branch_mode == TaskDeliveryBranchMode::TaskBranch {
            Self::TaskBranch {
                push: delivery.push,
            }
        } else {
            Self::CurrentBranch {
                push: Some(delivery.push),
            }
        }
    }

    fn rehearsal_stale_context(&self) -> &'static str {
        match self {
            Self::CurrentBranch { .. } => "rehearsal",
            Self::TaskBranch { .. } => "task branch rehearsal",
            Self::PullRequest { .. } => "PR rehearsal",
        }
    }

    fn remote_push_after_current_branch_delivery(&self, default_push: bool) -> bool {
        match self {
            Self::CurrentBranch { push } => push.unwrap_or(default_push),
            Self::TaskBranch { .. } | Self::PullRequest { .. } => false,
        }
    }

    fn title(&self, task_id: Uuid) -> String {
        match self {
            Self::CurrentBranch { .. } => format!("deliver task {task_id}"),
            Self::TaskBranch { .. } => format!("deliver task {task_id} to task branch"),
            Self::PullRequest { .. } => format!("create PR for task {task_id}"),
        }
    }

    fn remote_sync_reason(&self, task_id: Uuid) -> String {
        match self {
            Self::PullRequest { .. } => format!("before delivering completed task {task_id} as PR"),
            Self::CurrentBranch { .. } | Self::TaskBranch { .. } => {
                format!("before delivering completed task {task_id}")
            }
        }
    }

    fn source_reason(&self, task_id: Uuid) -> String {
        match self {
            Self::PullRequest { .. } => format!("task {task_id} PR"),
            Self::CurrentBranch { .. } | Self::TaskBranch { .. } => format!("task {task_id}"),
        }
    }

    fn queue_log(&self) -> &'static str {
        match self {
            Self::PullRequest { .. } => "queued task PR delivery",
            Self::CurrentBranch { .. } | Self::TaskBranch { .. } => "queued task delivery",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum QueueItemKind {
    TaskDelivery {
        #[serde(rename = "task_id")]
        task_id: Uuid,
        step: String,
        destination: QueueTaskDeliveryDestination,
    },
    GitCommand {
        args: Vec<String>,
        queue_commit: bool,
        stage_all: bool,
    },
    SelectedPathsCommit {
        paths: Vec<String>,
    },
    RemoteSync {
        reason: String,
        allow_dirty: bool,
    },
    RemotePush {
        #[serde(rename = "task_id")]
        task_id: Uuid,
        apply_item_id: Uuid,
        target: RemotePushTarget,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemotePushTarget {
    commit: String,
    #[serde(flatten)]
    branch: PushBranch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[serde(deny_unknown_fields)]
enum PushBranch {
    Resolved(RemoteBranch),
    FromDelivery { source_ref: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteBranch {
    remote: String,
    branch_ref: String,
}

impl RemoteBranch {
    fn for_delivery(repo: &GitRepo, source_ref: &str) -> Result<Self> {
        if !source_ref.starts_with("refs/heads/") {
            bail!("automatic push requires a delivery on a local branch");
        }
        run_git_checked_at(&repo.root, ["check-ref-format", source_ref])?;
        let mapping = run_git_at(
            &repo.root,
            [
                "for-each-ref",
                "--format=%(refname)%09%(push:remotename)%09%(push:remoteref)%09%(upstream:remotename)%09%(upstream:remoteref)",
                source_ref,
            ],
        )?;
        let fields: Vec<_> = mapping
            .lines()
            .next()
            .unwrap_or_default()
            .split('\t')
            .collect();
        let [local, remote, push_ref, upstream_remote, upstream_ref] = fields[..] else {
            bail!("cannot determine push mapping for delivered branch {source_ref}");
        };
        if local != source_ref {
            bail!("delivered branch {source_ref} no longer exists");
        }
        let remotes = run_git_at(&repo.root, ["remote"])?;
        let names = remotes.lines().collect::<Vec<_>>();
        let remote = match (remote, names.as_slice()) {
            ("", [only_remote]) => only_remote,
            ("", _) => "origin",
            (configured, _) if names.contains(&configured) => configured,
            (configured, _) => {
                bail!("configured push remote '{configured}' does not exist for {source_ref}")
            }
        };
        let branch_ref = if push_ref.is_empty() {
            // Git exposes an explicit remote push refspec through push:remoteref.
            // For push.default=upstream the remote branch comes from the upstream.
            let refspec = run_git_at(
                &repo.root,
                [
                    "config",
                    "--default",
                    "",
                    "--get",
                    &format!("remote.{remote}.push"),
                ],
            )?;
            if !refspec.trim().is_empty() && refspec.trim() != ":" {
                bail!("no remote branch mapping for {source_ref} in remote.{remote}.push");
            }
            let mode = run_git_at(
                &repo.root,
                ["config", "--default", "simple", "--get", "push.default"],
            )?;
            match mode.trim().to_ascii_lowercase().as_str() {
                _ if refspec.trim() == ":" => source_ref,
                "upstream" | "tracking"
                    if remote == upstream_remote && !upstream_ref.is_empty() =>
                {
                    upstream_ref
                }
                "simple" if remote == upstream_remote && source_ref != upstream_ref => {
                    bail!("push.default=simple requires a same-name upstream for {source_ref}")
                }
                "simple" | "current" | "matching" => source_ref,
                mode => bail!("no push destination for {source_ref} with push.default={mode}"),
            }
        } else {
            push_ref
        };
        if !branch_ref.starts_with("refs/heads/") {
            bail!("push destination for {source_ref} must be a branch: {branch_ref}");
        }
        Ok(Self {
            remote: remote.to_owned(),
            branch_ref: branch_ref.to_owned(),
        })
    }
}

impl RemotePushTarget {
    fn from_delivery(source_ref: &str, commit: &str) -> Self {
        Self {
            branch: PushBranch::FromDelivery {
                source_ref: source_ref.to_owned(),
            },
            commit: commit.to_owned(),
        }
    }

    fn valid_commit_id(commit: &str) -> bool {
        matches!(commit.len(), 40 | 64)
            && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
            && commit.bytes().any(|byte| byte != b'0')
    }

    fn push(&self, repo: &GitRepo, delivered: &TaskGitCommit) -> Result<GitCommandOutput> {
        let PushBranch::Resolved(branch) = &self.branch else {
            bail!("missing resolved remote push destination");
        };
        if self.commit != delivered.sha
            || !Self::valid_commit_id(&self.commit)
            || !branch.branch_ref.starts_with("refs/heads/")
        {
            bail!("invalid remote push target for delivered commit");
        }
        run_git_checked_at(&repo.root, ["check-ref-format", &branch.branch_ref])?;
        // A removed remote name must not be interpreted as a filesystem destination.
        run_git_checked_at(
            &repo.root,
            ["remote", "get-url", "--push", "--", &branch.remote],
        )?;
        let refspec = format!("{}:{}", self.commit, branch.branch_ref);
        run_git_raw_at(
            &repo.root,
            [
                "push",
                "--no-follow-tags",
                "--recurse-submodules=check",
                "--",
                &branch.remote,
                &refspec,
            ],
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum QueueItemSource {
    User {
        label: String,
    },
    Task {
        #[serde(rename = "task_id")]
        task_id: Uuid,
    },
    System {
        reason: String,
    },
}

pub type QueueCommitMessage = CommitMessage;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueConflictResolutionMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_head: Option<String>,
    pub attempt_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pooled_worktree_path: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_patch_path: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_question: Option<String>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub remaining_questions: VecDeque<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prior_answers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_target: Option<DirectTargetConflict>,
}

fn conflict_question_text(question: &HarnessUserQuestion) -> String {
    let choices = question
        .options
        .iter()
        .map(|o| format!("{} ({})", o.label, o.description))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{}\n{choices}", question.question)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectTargetConflict {
    operation: DirectConflictOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<String>,
    scope: DirectRecoveryScopeSnapshot,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueTaskDeliveryRehearsalMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_head_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_head: Option<String>,
    pub attempt_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pooled_worktree_path: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rehearsed_patch_path: Option<Utf8PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub target_replay_started: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueItem {
    pub id: Uuid,
    pub kind: QueueItemKind,
    pub status: QueueItemStatus,
    pub phase: QueuePhase,
    pub source: QueueItemSource,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<OffsetDateTime>,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_snapshot: Option<Box<PromptSnapshot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_commit_message: Option<QueueCommitMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_delivery_rehearsal: Option<QueueTaskDeliveryRehearsalMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_resolution: Option<QueueConflictResolutionMetadata>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cancelled_by_user: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ai_conflict_recovery_attempted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ai_conflict_recovery_conflicted_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub confirmed: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueState {
    pub paused: bool,
}

impl QueueItem {
    fn new(kind: QueueItemKind, source: QueueItemSource) -> Self {
        let now = OffsetDateTime::now_utc();
        Self {
            id: Uuid::new_v4(),
            kind,
            status: QueueItemStatus::Pending,
            phase: QueuePhase::Queued,
            source,
            created_at: now,
            updated_at: now,
            started_at: None,
            completed_at: None,
            warnings: Vec::new(),
            prompt_snapshot: None,
            generated_commit_message: None,
            task_delivery_rehearsal: None,
            conflict_resolution: None,
            cancelled_by_user: false,
            ai_conflict_recovery_attempted: false,
            ai_conflict_recovery_conflicted_paths: Vec::new(),
            error: None,
            confirmed: false,
        }
    }

    fn touch(&mut self) {
        self.updated_at = OffsetDateTime::now_utc();
    }

    fn reset_to_pending(&mut self) {
        self.cancelled_by_user = false;
        self.status = QueueItemStatus::Pending;
        self.phase = QueuePhase::Queued;
        self.error = None;
        self.started_at = None;
        self.completed_at = None;
        self.task_delivery_rehearsal = None;
        self.conflict_resolution = None;
        self.touch();
    }

    fn mark_running(&mut self) {
        self.status = QueueItemStatus::Running;
        self.started_at = Some(OffsetDateTime::now_utc());
        self.completed_at = None;
        self.error = None;
        self.touch();
    }

    fn mark_finished(&mut self, status: QueueItemStatus) {
        self.status = status;
        if matches!(
            status,
            QueueItemStatus::Succeeded | QueueItemStatus::Reworked
        ) {
            self.phase = QueuePhase::Completed;
        }
        if status == QueueItemStatus::Succeeded {
            self.error = None;
        }
        if status != QueueItemStatus::Running {
            self.completed_at = Some(OffsetDateTime::now_utc());
        }
        self.touch();
    }

    fn mark_cancelled(&mut self) {
        self.status = QueueItemStatus::Cancelled;
        self.phase = QueuePhase::Completed;
        self.completed_at = Some(OffsetDateTime::now_utc());
        self.touch();
    }

    fn mark_interrupted(&mut self) {
        self.status = QueueItemStatus::Interrupted;
        self.phase = QueuePhase::Queued;
        self.error = Some("queue item was interrupted before completion".to_owned());
        self.started_at = None;
        self.touch();
    }

    pub fn title(&self) -> String {
        match &self.kind {
            QueueItemKind::TaskDelivery {
                task_id,
                destination,
                ..
            } => destination.title(*task_id),
            QueueItemKind::GitCommand {
                args,
                queue_commit,
                stage_all,
            } => {
                let prefix = if *queue_commit {
                    "git+commit"
                } else if *stage_all {
                    "git+stage"
                } else {
                    "git"
                };
                format!("{prefix} {}", args.join(" "))
            }
            QueueItemKind::SelectedPathsCommit { paths } => {
                format!("commit {} selected path(s)", paths.len())
            }
            QueueItemKind::RemoteSync { .. } => "remote sync".to_owned(),
            QueueItemKind::RemotePush { task_id, .. } => format!("remote push for task {task_id}"),
        }
    }

    pub fn is_high_risk(&self) -> bool {
        matches!(
            &self.kind,
            QueueItemKind::GitCommand { args, .. }
                if classify_git_command(args) == GitCommandClass::HighRisk
        )
    }

    pub fn needs_confirmation(&self) -> bool {
        self.is_high_risk() && !self.confirmed
    }
}

pub fn queue_recovery_detail_lines(item: &QueueItem) -> Vec<String> {
    if !matches!(
        item.status,
        QueueItemStatus::Blocked | QueueItemStatus::Conflict
    ) {
        return Vec::new();
    }

    let mut lines = Vec::new();
    let mut retained_worktrees = Vec::new();
    let mut conflicted_paths = Vec::new();
    let mut failure_reasons = Vec::new();

    if let Some(rehearsal) = item.task_delivery_rehearsal.as_ref() {
        if let Some(path) = rehearsal.pooled_worktree_path.as_ref() {
            push_unique(&mut retained_worktrees, path.as_str());
        }
        if let Some(reason) = rehearsal.failure_reason.as_deref() {
            push_unique(&mut failure_reasons, reason);
        }
    }
    if let Some(conflict) = item.conflict_resolution.as_ref() {
        if let Some(path) = conflict.pooled_worktree_path.as_ref() {
            push_unique(&mut retained_worktrees, path.as_str());
        }
        if let Some(reason) = conflict.failure_reason.as_deref() {
            push_unique(&mut failure_reasons, reason);
        }
    }

    for path in retained_worktrees {
        lines.push(format!("retained_worktree: {path}"));
    }
    for path in &item.ai_conflict_recovery_conflicted_paths {
        push_unique(&mut conflicted_paths, path);
    }
    for path in conflicted_paths {
        lines.push(format!("conflicted_path: {path}"));
    }
    for reason in failure_reasons {
        lines.push(format!("failure_reason: {reason}"));
    }
    if let Some(path) = item
        .task_delivery_rehearsal
        .as_ref()
        .and_then(|metadata| metadata.rehearsed_patch_path.as_ref())
    {
        lines.push(format!("rehearsed_patch: {}", path.as_str()));
    }
    if let Some(path) = item
        .conflict_resolution
        .as_ref()
        .and_then(|metadata| metadata.resolved_patch_path.as_ref())
    {
        lines.push(format!("resolved_patch: {}", path.as_str()));
    }

    lines.push(format!("next: forgra queue retry {}", item.id));
    lines.push(format!("next: forgra queue cancel {}", item.id));
    lines.push(format!("next: forgra queue logs {}", item.id));
    lines
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if !value.is_empty() && !values.iter().any(|existing| existing == value) {
        values.push(value.to_owned());
    }
}

impl QueueBlockedItem {
    fn from_item(item: &QueueItem) -> Self {
        let item = redacted_queue_item_for_persistence(item);
        Self {
            id: item.id,
            title: item.title(),
            status: item.status,
            phase: item.phase,
            error: item.error.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitCommandClass {
    ReadOnly,
    Mutating,
    HighRisk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedGitQueueCommand {
    pub args: Vec<String>,
    pub queue_commit: bool,
    pub stage_all: bool,
}

#[derive(Debug, Clone)]
pub struct QueueStore {
    base: Utf8PathBuf,
}

#[derive(Debug)]
struct QueueItemScan {
    items: Vec<QueueItem>,
    quarantined: usize,
    unsupported: Vec<String>,
}

impl QueueStore {
    pub fn new(base: impl Into<Utf8PathBuf>) -> Self {
        Self { base: base.into() }
    }

    pub fn base(&self) -> &Utf8Path {
        &self.base
    }

    pub fn root(&self) -> Utf8PathBuf {
        forgra_root(&self.base).join(QUEUE_DIR)
    }

    pub fn items_dir(&self) -> Utf8PathBuf {
        self.root().join(ITEMS_DIR)
    }

    pub fn logs_dir(&self) -> Utf8PathBuf {
        self.root().join(LOGS_DIR)
    }

    pub fn resolved_patches_dir(&self) -> Utf8PathBuf {
        self.root().join(RESOLVED_PATCHES_DIR)
    }

    pub fn state_path(&self) -> Utf8PathBuf {
        self.root().join(STATE_FILE)
    }

    pub fn drain_lock_path(&self) -> Utf8PathBuf {
        self.root().join(DRAIN_LOCK_FILE)
    }

    fn enqueue_lock_path(&self) -> Utf8PathBuf {
        self.root().join(ENQUEUE_LOCK_FILE)
    }

    pub fn ensure(&self) -> Result<()> {
        if let Some(repo) = GitRepo::discover(&self.base)? {
            repo.ensure_forgra_excluded()?;
        }
        fs::create_dir_all(self.items_dir())?;
        fs::create_dir_all(self.logs_dir())?;
        fs::create_dir_all(self.resolved_patches_dir())?;
        Ok(())
    }

    pub fn list_items(&self) -> Result<Vec<QueueItem>> {
        Ok(self.list_items_with_quarantine()?.items)
    }

    pub(crate) fn list_items_for_cli(&self) -> Result<Vec<QueueItem>> {
        let scan = self.list_items_with_quarantine()?;
        if !scan.unsupported.is_empty() {
            eprintln!(
                "skipped {} unsupported queue item(s): {}",
                scan.unsupported.len(),
                scan.unsupported.join(", ")
            );
        }
        Ok(scan.items)
    }

    pub(crate) fn list_items_for_drain(&self) -> Result<Vec<QueueItem>> {
        let scan = self.list_items_with_quarantine()?;
        if !scan.unsupported.is_empty() {
            return Err(crate::artifacts::UnsupportedRecord(format!(
                "queue drain paused for {} unsupported item(s): {}",
                scan.unsupported.len(),
                scan.unsupported.join(", ")
            ))
            .into());
        }
        if scan.quarantined > 0 {
            bail!(
                "queue drain stopped because {} corrupt queue item JSON file(s) were quarantined",
                scan.quarantined
            );
        }
        Ok(scan.items)
    }

    fn list_items_with_quarantine(&self) -> Result<QueueItemScan> {
        let items_dir = self.items_dir();
        if !items_dir.exists() {
            return Ok(QueueItemScan {
                items: Vec::new(),
                quarantined: 0,
                unsupported: Vec::new(),
            });
        }
        let mut items = Vec::new();
        let mut quarantined = 0;
        let mut unsupported = Vec::new();
        for entry in fs::read_dir(&items_dir).with_context(|| format!("reading {items_dir}"))? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = utf8_path_buf(entry.path(), "queue item path")?;
            if path.extension() != Some("json") {
                continue;
            }
            match self.load_item(&path) {
                Ok(item) => items.push(item),
                Err(error) if !error.is::<serde_json::Error>() => {
                    unsupported.push(format!("{error:#}"))
                }
                Err(error) => {
                    quarantined += 1;
                    quarantine_corrupt_json(&path, "queue item", &error);
                }
            }
        }
        if !unsupported.is_empty() {
            tracing::warn!(
                "skipped {} unsupported queue item(s): {}",
                unsupported.len(),
                unsupported.join(", ")
            );
        }
        Ok(QueueItemScan {
            unsupported,
            items: order_queue_items(items),
            quarantined,
        })
    }

    fn load_item(&self, path: &Utf8Path) -> Result<QueueItem> {
        let item: QueueItem = read_json(path)?;
        if matches!(&item.kind, QueueItemKind::TaskDelivery { step, .. } if step == "checks") {
            return Err(crate::artifacts::UnsupportedRecord(format!(
                "{path}: obsolete task delivery step checks"
            ))
            .into());
        }
        if path.file_stem() != Some(item.id.to_string().as_str()) || item.prompt_snapshot.is_none()
        {
            return Err(crate::artifacts::UnsupportedRecord(format!(
                "{path}: missing prompt snapshot or invalid queue item identity"
            ))
            .into());
        }
        if let Some(replay) = &item.task_delivery_rehearsal
            && replay.target_replay_started
        {
            for (field, value) in [
                ("target_head_ref", replay.target_head_ref.as_deref()),
                ("base_head", replay.base_head.as_deref()),
                (
                    "rehearsed_patch_path",
                    replay
                        .rehearsed_patch_path
                        .as_ref()
                        .map(|path| path.as_str()),
                ),
            ] {
                if value.is_none_or(|value| value.trim().is_empty()) {
                    return Err(crate::artifacts::UnsupportedRecord(format!(
                        "{path}: missing task_delivery_rehearsal.{field} for started replay"
                    ))
                    .into());
                }
            }
        }
        let pause = self.logs_dir().join(format!("{}-acp.json", item.id));
        for sidecar in [
            pause.with_extension("session.json"),
            pause.with_extension("answer.json"),
            pause,
        ] {
            if sidecar.try_exists()? {
                // A broken sidecar must never cause the queue item itself to be quarantined.
                crate::harness_adapters::AcpRecovery::validate_record(&sidecar)
                    .map_err(|error| anyhow!("invalid recovery data for {path}: {error:#}"))?;
            }
        }
        Ok(item)
    }

    pub fn read_item(&self, id: Uuid) -> Result<QueueItem> {
        self.load_item(&self.item_path(id))
    }

    pub fn write_item(&self, item: &QueueItem) -> Result<()> {
        self.ensure()?;
        self.persist_item(item)
    }

    fn persist_item(&self, item: &QueueItem) -> Result<()> {
        let mut item = redacted_queue_item_for_persistence(item);
        if self.item_path(item.id).try_exists()? {
            item.prompt_snapshot = self.read_item(item.id)?.prompt_snapshot;
        }
        if item.prompt_snapshot.is_none() {
            let catalog = PromptCatalog::load_from_owner(&self.base)?;
            item.prompt_snapshot = Some(Box::new(catalog.snapshot_for_workflow("__queue")));
            item.warnings.extend(
                item.prompt_snapshot
                    .as_ref()
                    .into_iter()
                    .flat_map(|snapshot| snapshot.warnings.iter().cloned()),
            );
            item.warnings.sort();
            item.warnings.dedup();
        }
        write_json(self.item_path(item.id), &item)
    }

    pub fn scrub_obsolete_codex_trust_warnings(
        &self,
        evaluation: &CodexTrustEvaluation,
    ) -> Result<usize> {
        self.scrub_obsolete_trust_warnings(|warnings| {
            filter_obsolete_trust_warnings(warnings, |warning| {
                codex_trust_warning_is_obsolete(warning, evaluation)
            })
        })
    }

    pub fn scrub_obsolete_opencode_trust_warnings(
        &self,
        evaluation: &crate::opencode_trust::OpenCodeTrustEvaluation,
    ) -> Result<usize> {
        self.scrub_obsolete_trust_warnings(|warnings| {
            filter_obsolete_trust_warnings(warnings, |warning| {
                crate::opencode_trust::opencode_trust_warning_is_obsolete(warning, evaluation)
            })
        })
    }

    fn scrub_obsolete_trust_warnings(
        &self,
        filter: impl Fn(&[String]) -> Vec<String>,
    ) -> Result<usize> {
        self.ensure()?;
        let _drain_lock = match QueueDrainLock::acquire(self)? {
            QueueDrainLockAttempt::Acquired(acquired) => acquired.lock,
            QueueDrainLockAttempt::Busy(_busy) => return Ok(0),
        };
        let mut changed = 0;
        for mut item in self.list_items_for_drain()? {
            let warnings = filter(&item.warnings);
            if warnings == item.warnings {
                continue;
            }
            item.warnings = warnings;
            item.touch();
            self.write_item(&item)?;
            changed += 1;
        }
        Ok(changed)
    }

    pub fn item_path(&self, id: Uuid) -> Utf8PathBuf {
        self.items_dir().join(format!("{id}.json"))
    }

    pub fn log_path(&self, id: Uuid) -> Utf8PathBuf {
        self.logs_dir().join(format!("{id}.log"))
    }

    pub fn resolved_patch_path(&self, id: Uuid, attempt_count: u32) -> Utf8PathBuf {
        self.resolved_patches_dir()
            .join(format!("{id}.{attempt_count}.patch"))
    }

    pub fn rehearsed_patch_path(&self, id: Uuid, attempt_count: u32) -> Utf8PathBuf {
        self.resolved_patches_dir()
            .join(format!("{id}.{attempt_count}.rehearsed.patch"))
    }

    pub fn read_logs(&self, id: Uuid) -> Result<String> {
        let path = self.log_path(id);
        if !path.exists() {
            return Ok(String::new());
        }
        fs::read_to_string(path).map_err(Into::into)
    }

    pub fn read_state(&self) -> Result<QueueState> {
        let path = self.state_path();
        if !path.exists() {
            return Ok(QueueState::default());
        }
        match read_json(&path) {
            Ok(state) => Ok(state),
            Err(error) if !error.is::<serde_json::Error>() => Err(error),
            Err(error) => {
                quarantine_corrupt_json(&path, "queue state", &error);
                Ok(QueueState::default())
            }
        }
    }

    pub fn set_paused(&self, paused: bool) -> Result<QueueState> {
        self.ensure()?;
        self.read_state()?;
        let state = QueueState { paused };
        write_json(self.state_path(), &state)?;
        Ok(state)
    }

    pub fn append_log(&self, id: Uuid, text: impl AsRef<str>) -> Result<()> {
        self.ensure()?;
        self.append_log_entry(id, text.as_ref())
    }

    fn append_log_entry(&self, id: Uuid, text: &str) -> Result<()> {
        let text = redact_secrets(text);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_path(id))?;
        file.write_all(text.as_bytes())?;
        if !text.ends_with('\n') {
            writeln!(file)?;
        }
        file.flush()?;
        Ok(())
    }

    pub fn recover_interrupted(&self) -> Result<usize> {
        let mut count = 0;
        for mut item in self.list_items_for_drain()? {
            if item.status == QueueItemStatus::Running {
                item.mark_interrupted();
                self.write_item(&item)?;
                count += 1;
            } else if item.status.drain_state() == QueueDrainState::Completed {
                self.cleanup_conflict_resolution_lease(&mut item, false)?;
            }
        }
        Ok(count)
    }

    pub fn recover_interrupted_with_drain_lock(&self) -> Result<QueueRecoveryReport> {
        self.ensure()?;
        let lock = match QueueDrainLock::acquire(self)? {
            QueueDrainLockAttempt::Acquired(acquired) => acquired.lock,
            QueueDrainLockAttempt::Busy(busy) => {
                return Ok(QueueRecoveryReport {
                    recovered: 0,
                    busy: Some(busy),
                });
            }
        };
        let recovered = self.recover_interrupted()?;
        drop(lock);
        Ok(QueueRecoveryReport {
            recovered,
            busy: None,
        })
    }

    // Call under the enqueue lock. A workflow that obtains execution ownership
    // after this probe must wait for this transaction before admission.
    fn delivery_execution_busy(&self, item: &QueueItem) -> Result<bool> {
        let Some(id) = crate::task_delivery::delivery_queue_item_task_id(item) else {
            return Ok(false);
        };
        Ok(crate::artifacts::task_root(self.base(), id).try_exists()?
            && ArtifactStore::open(self.base(), id)?
                .try_acquire_execution_lock()?
                .is_none())
    }

    pub fn retry_item(&self, id: Uuid) -> Result<QueueItem> {
        let _enqueue_lock = self.acquire_task_delivery_enqueue_lock()?;
        let mut item = self.read_item(id)?;
        if item.status == QueueItemStatus::Running {
            bail!("cannot retry a running queue item");
        }
        if self.delivery_execution_busy(&item)? {
            bail!("cannot retry delivery during task execution");
        }
        if let Some(task_id) = crate::task_delivery::delivery_queue_item_task_id(&item)
            && self.list_items_for_drain()?.iter().any(|other| {
                other.id != id
                    && delivery_queue_item_matches(other, task_id)
                    && crate::task_delivery::delivery_queue_status_is_outstanding(other.status)
            })
        {
            bail!("task {task_id} already has another outstanding delivery");
        }
        let direct = item.conflict_resolution.clone().filter(|metadata| {
            metadata.direct_target.is_some()
                && matches!(
                    item.status,
                    QueueItemStatus::Conflict | QueueItemStatus::WaitingForUser
                )
        });
        let preserved_rehearsal = preserved_task_delivery_rehearsal_for_retry(&item);
        let preserved_conflict = if preserved_rehearsal.is_none() {
            preserved_task_delivery_conflict_for_retry(&item)
        } else {
            None
        };
        if preserved_rehearsal.is_some() {
            self.cleanup_conflict_resolution_lease(&mut item, false)?;
            if let Some(metadata) = item.conflict_resolution.as_ref()
                && let Some(path) = metadata.resolved_patch_path.as_ref()
            {
                remove_file_if_exists(path)?;
            }
        } else if preserved_conflict.is_some() {
            if let Some(metadata) = item.task_delivery_rehearsal.as_ref()
                && let Some(path) = metadata.rehearsed_patch_path.as_ref()
            {
                remove_file_if_exists(path)?;
            }
            if let Some(metadata) = item.conflict_resolution.as_ref()
                && let Some(path) = metadata.resolved_patch_path.as_ref()
            {
                remove_file_if_exists(path)?;
            }
        } else {
            self.cleanup_conflict_resolution_lease(&mut item, true)?;
        }
        item.reset_to_pending();
        if let Some(mut metadata) = direct {
            // An explicit retry follows the manual resolution path.
            metadata.pending_question = None;
            metadata.remaining_questions.clear();
            metadata.prior_answers.clear();
            metadata.question_answer = None;
            item.conflict_resolution = Some(metadata);
        }
        if let Some(rehearsal) = preserved_rehearsal {
            item.task_delivery_rehearsal = Some(rehearsal);
        } else if let Some(preserved) = preserved_conflict {
            item.task_delivery_rehearsal = Some(preserved.rehearsal);
            item.conflict_resolution = Some(preserved.conflict);
        }
        if let Some(task_id) = crate::task_delivery::delivery_queue_item_task_id(&item) {
            let metadata = ArtifactStore::open(&self.base, task_id)?.read_metadata()?;
            if metadata.git_commit.is_none() {
                crate::checkout_gate::bind_item(&self.base, &metadata, id)?;
            }
        }
        self.write_item(&item)?;
        self.append_log(id, "queued for retry")?;
        Ok(item)
    }

    pub fn cancel_item(&self, id: Uuid) -> Result<QueueItem> {
        let _enqueue_lock = self.acquire_task_delivery_enqueue_lock()?;
        let mut item = self.read_item(id)?;
        if item.status == QueueItemStatus::Running {
            bail!("cannot cancel a running queue item");
        }
        if self.delivery_execution_busy(&item)? {
            bail!("cannot cancel delivery during task execution");
        }
        // Close the pending-enqueue window while the item is still outstanding.
        // A crash after cancellation must not let startup enqueue a replacement.
        let task = if let Some(task_id) = crate::task_delivery::delivery_queue_item_task_id(&item)
            && (crate::task_delivery::delivery_queue_status_is_outstanding(item.status)
                || item.status == QueueItemStatus::Cancelled)
            && crate::artifacts::task_root(&self.base, task_id).try_exists()?
        {
            Some(ArtifactStore::open(&self.base, task_id)?.complete_pending_delivery()?)
        } else {
            None
        };
        self.cleanup_conflict_resolution_lease(&mut item, false)?;
        item.cancelled_by_user = true;
        item.mark_cancelled();
        self.write_item(&item)?;
        if let Some(metadata) = task {
            crate::checkout_gate::finish_item(&self.base, &metadata, id, true)?;
        }
        self.append_log(id, "cancelled")?;
        Ok(item)
    }

    pub fn confirm_item(&self, id: Uuid) -> Result<QueueItem> {
        let _lock = self.acquire_task_delivery_enqueue_lock()?;
        let mut item = self.read_item(id)?;
        if item.status == QueueItemStatus::WaitingForUser {
            return self.answer_conflict_question_locked(
                id,
                "User confirmed the conflict-resolution retry after reviewing the question in the TUI.",
            );
        }
        if item.status != QueueItemStatus::ConfirmationRequired {
            bail!("queue item {id} is not waiting for confirmation");
        }
        item.confirmed = true;
        item.reset_to_pending();
        self.write_item(&item)?;
        self.append_log(id, "high-risk git command confirmed")?;
        Ok(item)
    }

    pub fn answer_conflict_question(&self, id: Uuid, answer: &str) -> Result<QueueItem> {
        let _lock = self.acquire_task_delivery_enqueue_lock()?;
        self.answer_conflict_question_locked(id, answer)
    }

    fn answer_conflict_question_locked(&self, id: Uuid, answer: &str) -> Result<QueueItem> {
        let answer = answer.trim();
        if answer.is_empty() {
            bail!("queue conflict answer must be non-empty");
        }
        let mut item = self.read_item(id)?;
        if item.status != QueueItemStatus::WaitingForUser {
            bail!("queue item {id} is not waiting for a conflict answer");
        }
        let mut conflict = item
            .conflict_resolution
            .take()
            .ok_or_else(|| anyhow!("queue item {id} has no conflict-resolution state"))?;
        let question = conflict
            .pending_question
            .take()
            .ok_or_else(|| anyhow!("queue item {id} has no pending conflict question"))?;
        crate::harness_adapters::AcpRecovery::record_queue_answer(
            &self.logs_dir().join(format!("{id}-acp.json")),
            &question,
            answer,
        )?;
        if let Some(next) = conflict.remaining_questions.pop_front() {
            conflict
                .prior_answers
                .push(format!("{question}\nAnswer: {answer}"));
            conflict.pending_question = Some(next.clone());
            item.error = Some(next);
            item.touch();
        } else {
            conflict.question_answer = Some(if conflict.prior_answers.is_empty() {
                answer.to_owned()
            } else {
                conflict
                    .prior_answers
                    .push(format!("{question}\nAnswer: {answer}"));
                std::mem::take(&mut conflict.prior_answers).join("\n\n")
            });
            item.ai_conflict_recovery_attempted = false;
            item.reset_to_pending();
        }
        item.conflict_resolution = Some(conflict);
        self.write_item(&item)?;
        self.append_log(id, format!("conflict question answered: {answer}"))?;
        Ok(item)
    }

    fn cleanup_conflict_resolution_lease(
        &self,
        item: &mut QueueItem,
        clear_metadata: bool,
    ) -> Result<bool> {
        let mut released = false;
        if let QueueItemKind::TaskDelivery { task_id, .. } = &item.kind {
            let repo = GitRepo::require(&self.base)?;
            released = repo.release_pooled_worktree_by_owner(
                *task_id,
                &queue_resolver_pool_step_id(item.id),
            )?;
        }
        if clear_metadata {
            if let Some(metadata) = item.task_delivery_rehearsal.as_ref()
                && let Some(path) = metadata.rehearsed_patch_path.as_ref()
            {
                remove_file_if_exists(path)?;
            }
            if let Some(metadata) = item.conflict_resolution.as_ref()
                && let Some(path) = metadata.resolved_patch_path.as_ref()
            {
                remove_file_if_exists(path)?;
            }
            item.task_delivery_rehearsal = None;
            item.conflict_resolution = None;
        }
        Ok(released)
    }

    fn cleanup_completed_rehearsal_leases(&self) -> Result<()> {
        for mut item in self.list_items_for_drain()? {
            if item.status.drain_state() == QueueDrainState::Completed {
                self.cleanup_conflict_resolution_lease(&mut item, false)?;
            }
        }
        Ok(())
    }

    pub(crate) fn acquire_task_delivery_enqueue_lock(&self) -> Result<TaskDeliveryEnqueueLock> {
        fs::create_dir_all(self.root())?;
        let path = self.enqueue_lock_path();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("opening task delivery enqueue lock {path}"))?;
        let started_at = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(TaskDeliveryEnqueueLock { file }),
                Err(TryLockError::WouldBlock) => {
                    if started_at.elapsed() >= TASK_DELIVERY_ENQUEUE_LOCK_TIMEOUT {
                        bail!("timed out waiting for task delivery enqueue lock {path}");
                    }
                    std::thread::sleep(TASK_DELIVERY_ENQUEUE_LOCK_POLL);
                }
                Err(TryLockError::Error(error)) => {
                    return Err(error)
                        .with_context(|| format!("locking task delivery enqueue lock {path}"));
                }
            }
        }
    }
}

pub(crate) struct TaskDeliveryEnqueueLock {
    file: File,
}

impl Drop for TaskDeliveryEnqueueLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

struct QueueDrainLock {
    path: Utf8PathBuf,
    token: String,
}

struct AcquiredQueueDrainLock {
    lock: QueueDrainLock,
    recovered_stale: bool,
}

enum QueueDrainLockAttempt {
    Acquired(AcquiredQueueDrainLock),
    Busy(QueueDrainBusy),
}

#[derive(Debug, Serialize)]
struct QueueDrainLockFile {
    pid: u32,
    started_at: String,
    token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<Utf8PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    executable: Option<Utf8PathBuf>,
}

#[derive(Debug)]
struct ExistingQueueDrainLock {
    raw: String,
    pid: Option<u32>,
    started_at: Option<OffsetDateTime>,
    observed_at: Option<OffsetDateTime>,
    token: Option<String>,
    cwd: Option<String>,
    executable: Option<String>,
    malformed: bool,
}

enum ExistingDrainLockAction {
    Busy(QueueDrainBusy),
    RecoverStale,
}

pub(crate) fn lock_chat_transfer(base: &Utf8Path) -> Result<impl Drop> {
    let store = QueueStore::new(base);
    match QueueDrainLock::acquire(&store)? {
        QueueDrainLockAttempt::Acquired(acquired) => {
            if acquired.recovered_stale {
                store.recover_interrupted()?;
            }
            Ok(acquired.lock)
        }
        QueueDrainLockAttempt::Busy(_) => anyhow::bail!("Queue delivery is active"),
    }
}

impl QueueDrainLock {
    fn acquire(store: &QueueStore) -> Result<QueueDrainLockAttempt> {
        fs::create_dir_all(store.root())?;
        let path = store.drain_lock_path();
        let mut recovered_stale = false;
        for _ in 0..16 {
            let started_at = OffsetDateTime::now_utc();
            let token = Uuid::new_v4().to_string();
            match create_drain_lock_file(&path, started_at, &token) {
                Ok(()) => {
                    return Ok(QueueDrainLockAttempt::Acquired(AcquiredQueueDrainLock {
                        lock: QueueDrainLock { path, token },
                        recovered_stale,
                    }));
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    let existing = match ExistingQueueDrainLock::read(&path)? {
                        Some(existing) => existing,
                        None => continue,
                    };
                    match existing.action(&path) {
                        ExistingDrainLockAction::Busy(busy) => {
                            return Ok(QueueDrainLockAttempt::Busy(busy));
                        }
                        ExistingDrainLockAction::RecoverStale => {
                            if remove_drain_lock_if_unchanged(&path, &existing.raw)? {
                                recovered_stale = true;
                            }
                            continue;
                        }
                    }
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("creating queue drain lock {path}"));
                }
            }
        }
        bail!("queue drain lock at {path} changed too often while acquiring it")
    }
}

impl Drop for QueueDrainLock {
    fn drop(&mut self) {
        let Ok(Some(existing)) = ExistingQueueDrainLock::read(&self.path) else {
            return;
        };
        if existing.token.as_deref() == Some(self.token.as_str()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl ExistingQueueDrainLock {
    fn read(path: &Utf8Path) -> Result<Option<Self>> {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("reading {path}")),
        };
        let observed_at = fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(OffsetDateTime::from);
        let parsed = serde_json::from_str::<serde_json::Value>(&raw);
        let Ok(value) = parsed else {
            return Ok(Some(Self {
                raw,
                pid: None,
                started_at: None,
                observed_at,
                token: None,
                cwd: None,
                executable: None,
                malformed: true,
            }));
        };
        let pid = value
            .get("pid")
            .and_then(serde_json::Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid > 0);
        let started_at = value
            .get("started_at")
            .and_then(serde_json::Value::as_str)
            .and_then(|started_at| OffsetDateTime::parse(started_at, &Rfc3339).ok());
        let token = value
            .get("token")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let cwd = value
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let executable = value
            .get("executable")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        Ok(Some(Self {
            raw,
            pid,
            started_at,
            observed_at,
            token,
            cwd,
            executable,
            malformed: false,
        }))
    }

    fn action(&self, path: &Utf8Path) -> ExistingDrainLockAction {
        if let Some(pid) = self.pid {
            if process_is_alive(pid) {
                return ExistingDrainLockAction::Busy(self.busy(path));
            }
            return ExistingDrainLockAction::RecoverStale;
        }

        let now = OffsetDateTime::now_utc();
        let age_source = self.started_at.or(self.observed_at);
        if let Some(age_source) = age_source {
            let age = nonnegative_age(now, age_source);
            if age >= TimeDuration::seconds(PIDLESS_DRAIN_LOCK_STALE_AFTER_SECONDS) {
                return ExistingDrainLockAction::RecoverStale;
            }
        }
        ExistingDrainLockAction::Busy(self.busy(path))
    }

    fn busy(&self, path: &Utf8Path) -> QueueDrainBusy {
        let now = OffsetDateTime::now_utc();
        let age_source = self.started_at.or(self.observed_at);
        let age = age_source.map(|started_at| format_lock_age(nonnegative_age(now, started_at)));
        let mut parts = Vec::new();
        if self.malformed {
            parts.push("malformed drain lock".to_owned());
        }
        if let Some(pid) = self.pid {
            parts.push(format!("pid {pid}"));
        } else {
            parts.push("no usable pid".to_owned());
        }
        if let Some(started_at) = self.started_at {
            parts.push(format!("started {}", format_lock_timestamp(started_at)));
        }
        if let Some(age) = age.as_deref() {
            parts.push(format!("age {age}"));
        }
        if let Some(cwd) = self.cwd.as_deref() {
            parts.push(format!("cwd {cwd}"));
        }
        if let Some(executable) = self.executable.as_deref() {
            parts.push(format!("executable {executable}"));
        }
        parts.push(format!("lock {path}"));
        QueueDrainBusy {
            lock_path: path.to_path_buf(),
            pid: self.pid,
            started_at: self.started_at,
            age,
            diagnostic: parts.join(", "),
        }
    }
}

fn create_drain_lock_file(
    path: &Utf8Path,
    started_at: OffsetDateTime,
    token: &str,
) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let contents = QueueDrainLockFile {
        pid: std::process::id(),
        started_at: format_lock_timestamp(started_at),
        token: token.to_owned(),
        cwd: std::env::current_dir()
            .ok()
            .and_then(|path| Utf8PathBuf::from_path_buf(path).ok()),
        executable: std::env::current_exe()
            .ok()
            .and_then(|path| Utf8PathBuf::from_path_buf(path).ok()),
    };
    let text = serde_json::to_string_pretty(&contents)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    if let Err(error) = file
        .write_all(text.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn remove_drain_lock_if_unchanged(path: &Utf8Path, observed_raw: &str) -> Result<bool> {
    let current = match fs::read_to_string(path) {
        Ok(current) => current,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("reading {path}")),
    };
    if current != observed_raw {
        return Ok(false);
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("removing stale queue drain lock {path}")),
    }
}

fn format_lock_timestamp(value: OffsetDateTime) -> String {
    value.format(&Rfc3339).unwrap_or_else(|_| value.to_string())
}

fn nonnegative_age(now: OffsetDateTime, since: OffsetDateTime) -> TimeDuration {
    let age = now - since;
    if age.is_negative() {
        TimeDuration::seconds(0)
    } else {
        age
    }
}

fn format_lock_age(age: TimeDuration) -> String {
    let seconds = age.whole_seconds().max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 60 * 60 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60)
    }
}

#[cfg(windows)]
fn process_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, GetLastError, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == std::process::id() {
        return true;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut exit_code = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        let _ = CloseHandle(handle);
        ok != 0 && exit_code == STILL_ACTIVE as u32
    }
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    let result = unsafe { libc::kill(pid, 0) };
    if result == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(any(unix, windows)))]
fn process_is_alive(pid: u32) -> bool {
    pid == std::process::id()
}

fn order_queue_items(mut items: Vec<QueueItem>) -> Vec<QueueItem> {
    items.sort_by_key(|item| item.created_at);

    let non_push_items = items
        .iter()
        .filter(|item| !matches!(item.kind, QueueItemKind::RemotePush { .. }))
        .cloned()
        .collect::<Vec<_>>();
    let apply_items = non_push_items
        .iter()
        .filter_map(|item| match &item.kind {
            QueueItemKind::TaskDelivery {
                task_id,
                destination: QueueTaskDeliveryDestination::CurrentBranch { .. },
                ..
            } => Some((item.id, *task_id, item.created_at)),
            _ => None,
        })
        .collect::<Vec<_>>();

    let mut linked_pushes_by_apply = BTreeMap::<Uuid, Vec<QueueItem>>::new();
    let mut remaining_pushes = Vec::new();
    for item in items {
        let Some((task_id, apply_item_id)) = (match &item.kind {
            QueueItemKind::RemotePush {
                task_id,
                apply_item_id,
                ..
            } => Some((*task_id, *apply_item_id)),
            _ => None,
        }) else {
            continue;
        };

        if apply_items
            .iter()
            .any(|(item_id, id, _)| *item_id == apply_item_id && *id == task_id)
        {
            linked_pushes_by_apply
                .entry(apply_item_id)
                .or_default()
                .push(item);
        } else {
            remaining_pushes.push(item);
        }
    }

    let mut ordered = Vec::with_capacity(non_push_items.len() + remaining_pushes.len());
    for item in non_push_items {
        let item_id = item.id;
        ordered.push(item);
        let mut pushes = Vec::new();
        if let Some(linked_pushes) = linked_pushes_by_apply.remove(&item_id) {
            pushes.extend(linked_pushes);
        }
        if !pushes.is_empty() {
            pushes.sort_by_key(|push| push.created_at);
            ordered.extend(pushes);
        }
    }
    remaining_pushes.extend(linked_pushes_by_apply.into_values().flatten());
    remaining_pushes.sort_by_key(|item| item.created_at);
    ordered.extend(remaining_pushes);
    ordered
}

fn preserved_task_delivery_rehearsal_for_retry(
    item: &QueueItem,
) -> Option<QueueTaskDeliveryRehearsalMetadata> {
    let mut metadata = item.task_delivery_rehearsal.as_ref()?.clone();
    if !metadata.target_replay_started || metadata.rehearsed_patch_path.is_none() {
        return None;
    }
    metadata.pooled_worktree_path = None;
    metadata.failure_reason = None;
    Some(metadata)
}

struct PreservedTaskDeliveryConflict {
    rehearsal: QueueTaskDeliveryRehearsalMetadata,
    conflict: QueueConflictResolutionMetadata,
}

fn preserved_task_delivery_conflict_for_retry(
    item: &QueueItem,
) -> Option<PreservedTaskDeliveryConflict> {
    if item.status != QueueItemStatus::Conflict
        || !matches!(item.kind, QueueItemKind::TaskDelivery { .. })
    {
        return None;
    }

    let mut conflict = item.conflict_resolution.as_ref()?.clone();
    let worktree = conflict.pooled_worktree_path.clone()?;
    if item
        .task_delivery_rehearsal
        .as_ref()
        .is_some_and(|metadata| metadata.target_replay_started)
    {
        return None;
    }

    let attempt_count = conflict.attempt_count.max(1);
    conflict.attempt_count = attempt_count;
    conflict.pooled_worktree_path = Some(worktree.clone());
    conflict.resolved_patch_path = None;
    conflict.failure_reason = None;

    let mut rehearsal = item.task_delivery_rehearsal.clone().unwrap_or_default();
    rehearsal.base_head = rehearsal.base_head.or_else(|| conflict.base_head.clone());
    rehearsal.attempt_count = rehearsal.attempt_count.max(attempt_count);
    rehearsal.pooled_worktree_path = Some(worktree);
    rehearsal.rehearsed_patch_path = None;
    rehearsal.failure_reason = None;
    rehearsal.target_replay_started = false;

    Some(PreservedTaskDeliveryConflict {
        rehearsal,
        conflict,
    })
}

fn redacted_queue_item_for_persistence(item: &QueueItem) -> QueueItem {
    let mut item = item.clone();
    item.warnings = item
        .warnings
        .into_iter()
        .map(|warning| redact_secrets(&warning))
        .collect();
    if let Some(error) = item.error.as_mut() {
        *error = redact_secrets(error);
    }
    if let Some(rehearsal) = item.task_delivery_rehearsal.as_mut()
        && let Some(failure) = rehearsal.failure_reason.as_mut()
    {
        *failure = redact_secrets(failure);
    }
    if let Some(conflict) = item.conflict_resolution.as_mut()
        && let Some(failure) = conflict.failure_reason.as_mut()
    {
        *failure = redact_secrets(failure);
    }
    match &mut item.kind {
        QueueItemKind::GitCommand { args, .. } => {
            *args = redact_command_args(args);
        }
        QueueItemKind::RemoteSync { reason, .. } => {
            *reason = redact_secrets(reason);
        }
        QueueItemKind::TaskDelivery { .. }
        | QueueItemKind::RemotePush { .. }
        | QueueItemKind::SelectedPathsCommit { .. } => {}
    }
    match &mut item.source {
        QueueItemSource::User { label } => *label = redact_secrets(label),
        QueueItemSource::Task { .. } => {}
        QueueItemSource::System { reason } => *reason = redact_secrets(reason),
    }
    item
}

fn redacted_command_line(args: &[String]) -> String {
    redact_command_args(args).join(" ")
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskDeliveryReconciliationReport {
    pub enqueued: usize,
    pub marked_completed: usize,
    pub skipped_prior_delivery: usize,
    pub errors: Vec<String>,
}

pub fn task_has_any_prior_delivery_item(base: &Utf8Path, task_id: Uuid) -> Result<bool> {
    let store = QueueStore::new(base.to_path_buf());
    Ok(store
        .list_items_for_drain()?
        .iter()
        .any(|item| delivery_queue_item_matches(item, task_id)))
}

pub fn reconcile_pending_task_deliveries(
    base: &Utf8Path,
) -> Result<TaskDeliveryReconciliationReport> {
    let mut report = TaskDeliveryReconciliationReport::default();
    let tasks_dir = tasks_root(base);
    if !tasks_dir.exists() {
        return Ok(report);
    }

    let queue_store = QueueStore::new(base.to_path_buf());
    let queue_items = queue_store.list_items_for_drain()?;
    for entry in fs::read_dir(&tasks_dir).with_context(|| format!("reading {tasks_dir}"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let task_dir = utf8_path_buf(entry.path(), "task directory")?;
        let metadata_path = task_metadata_path(&task_dir);
        if !metadata_path.exists() {
            continue;
        }
        let Some(mut metadata) = read_execution_task_metadata_or_quarantine(
            &metadata_path,
            "task delivery reconciliation metadata",
        ) else {
            continue;
        };
        crate::checkout_gate::reconcile(base, &metadata, &queue_items)?;
        if metadata.status != TaskStatus::CompletedPendingDelivery
            || metadata.parent_subtask.is_some()
        {
            continue;
        }
        let store = ArtifactStore::open(base, metadata.id)?;
        if crate::checkout_gate::cancelled(base, &metadata)? {
            continue;
        }
        let has_patch = crate::checkout_gate::has_patch(&store)?;
        let state = crate::task_delivery::classify_task_delivery_for_parts(
            &metadata,
            has_patch,
            &queue_items,
        );
        let counts_prior_delivery = !matches!(state, TaskDeliveryState::NotRequired);
        match state {
            TaskDeliveryState::Delivered { .. }
            | TaskDeliveryState::InFlight { .. }
            | TaskDeliveryState::Blocked { .. }
            | TaskDeliveryState::NotRequired => {
                metadata = store.complete_pending_delivery()?;
                if !counts_prior_delivery && metadata.status == TaskStatus::Completed {
                    crate::checkout_gate::finish(base, &metadata, false)?;
                }
                report.marked_completed += 1;
                if counts_prior_delivery {
                    report.skipped_prior_delivery += 1;
                }
            }
            TaskDeliveryState::Ready => {
                reconcile_one_pending_delivery(base, &store, metadata, &mut report)?;
            }
            TaskDeliveryState::Problem(message) => {
                let message = format!(
                    "reconciling delivery for completed task {} failed: {message}",
                    metadata.id
                );
                store.append_history_event("delivery_reconciliation_error", &message, None)?;
                report.errors.push(message);
            }
        }
    }
    Ok(report)
}

fn reconcile_one_pending_delivery(
    base: &Utf8Path,
    store: &ArtifactStore,
    metadata: TaskMetadata,
    report: &mut TaskDeliveryReconciliationReport,
) -> Result<()> {
    match enqueue_task_delivery_from_metadata(
        base,
        &metadata,
        crate::artifacts::FINAL_PATCH_SELECTOR,
    ) {
        Ok(_) => {
            store.complete_pending_delivery()?;
            report.enqueued += 1;
            report.marked_completed += 1;
        }
        Err(error) => {
            let message = format!(
                "reconciling delivery for completed task {} failed: {error:#}",
                metadata.id
            );
            store.append_history_event("delivery_reconciliation_error", &message, None)?;
            report.errors.push(message);
        }
    }
    Ok(())
}

#[cfg(test)]
fn task_delivery_queue_item_matches(item: &QueueItem, task_id: Uuid) -> bool {
    delivery_queue_item_matches(item, task_id)
}

fn pending_task_delivery_queue_item_matches(item: &QueueItem, task_id: Uuid) -> bool {
    delivery_queue_item_matches(item, task_id)
        && item.status.drain_state() != QueueDrainState::Completed
}

pub fn cancel_active_task_delivery_items_for_task(
    base: &Utf8Path,
    task_id: Uuid,
    warning: &str,
) -> Result<Vec<Uuid>> {
    let store = QueueStore::new(base.to_path_buf());
    let lock = store.acquire_task_delivery_enqueue_lock()?;
    cancel_active_task_delivery_items_locked(&store, &lock, task_id, warning)
}

pub(crate) fn cancel_active_task_delivery_items_locked(
    store: &QueueStore,
    _lock: &TaskDeliveryEnqueueLock,
    task_id: Uuid,
    warning: &str,
) -> Result<Vec<Uuid>> {
    let items = store.list_items_for_drain()?;
    let running = items
        .iter()
        .filter(|item| {
            pending_task_delivery_queue_item_matches(item, task_id)
                && item.status == QueueItemStatus::Running
        })
        .map(|item| item.id.to_string())
        .collect::<Vec<_>>();
    if !running.is_empty() {
        bail!(
            "cannot cancel stale delivery for task {task_id} because {RUNNING_TASK_DELIVERY_ITEM_ERROR}: {}",
            running.join(", ")
        );
    }

    let warning = warning.trim();
    let warning = if warning.is_empty() {
        format!("task delivery cancelled because task {task_id} no longer has a patch to deliver")
    } else {
        warning.to_owned()
    };
    let mut cancelled = Vec::new();
    for mut item in items
        .into_iter()
        .filter(|item| pending_task_delivery_queue_item_matches(item, task_id))
    {
        store.cleanup_conflict_resolution_lease(&mut item, false)?;
        item.warnings.push(warning.clone());
        item.mark_cancelled();
        store.append_log(item.id, &warning)?;
        store.write_item(&item)?;
        cancelled.push(item.id);
    }
    Ok(cancelled)
}

pub fn enqueue_task_commit(
    base: &Utf8Path,
    task_id: Uuid,
    step: impl Into<String>,
) -> Result<Uuid> {
    enqueue_task_delivery(
        base,
        task_id,
        step,
        QueueTaskDeliveryDestination::current_branch_default_push(),
        false,
    )
}

pub fn enqueue_task_commit_with_delivery(
    base: &Utf8Path,
    task_id: Uuid,
    step: impl Into<String>,
    delivery: Option<TaskDeliveryOptions>,
) -> Result<Uuid> {
    let destination = delivery
        .map(QueueTaskDeliveryDestination::from_task_delivery_options)
        .unwrap_or_else(QueueTaskDeliveryDestination::current_branch_default_push);
    enqueue_task_delivery(base, task_id, step, destination, false)
}

fn enqueue_task_delivery(
    base: &Utf8Path,
    task_id: Uuid,
    step: impl Into<String>,
    destination: QueueTaskDeliveryDestination,
    automatic: bool,
) -> Result<Uuid> {
    let step = step.into();
    if step == "checks" {
        bail!("obsolete task delivery step checks");
    }
    let store = QueueStore::new(base.to_path_buf());
    store.ensure()?;
    let _lock = store.acquire_task_delivery_enqueue_lock()?;
    let state = validate_task_delivery_enqueue_request(base, &store, task_id)?;
    if let TaskDeliveryState::InFlight { queue_item_id, .. } = state {
        return Ok(queue_item_id);
    }
    let metadata = ArtifactStore::open(base, task_id)?.read_metadata()?;
    if automatic && crate::checkout_gate::cancelled(base, &metadata)? {
        bail!("delivery for task {task_id} was cancelled");
    }
    crate::checkout_gate::register(base, &metadata)?;
    enqueue_remote_sync(
        &store,
        destination.remote_sync_reason(task_id),
        false,
        QueueItemSource::System {
            reason: destination.source_reason(task_id),
        },
    )?;
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step,
            destination: destination.clone(),
        },
        QueueItemSource::Task { task_id },
    );
    item.warnings = task_delivery_step_warnings(base, task_id)?;
    crate::checkout_gate::bind_item(base, &metadata, item.id)?;
    write_queued_item(&store, item, destination.queue_log())
}

pub fn enqueue_task_delivery_from_metadata(
    base: &Utf8Path,
    metadata: &TaskMetadata,
    step: impl Into<String>,
) -> Result<Uuid> {
    let step = step.into();
    if let Some(delivery) = metadata.git_delivery.map(TaskDeliveryOptions::normalized) {
        return enqueue_task_delivery(
            base,
            metadata.id,
            step,
            QueueTaskDeliveryDestination::from_task_delivery_options(delivery),
            metadata.status == TaskStatus::CompletedPendingDelivery,
        );
    }

    let tracker_source = metadata.tracker_source();
    if tracker_source.is_some()
        && default_code_host_pr_mode(base)? == Some(GitHubPrMode::PullRequest)
    {
        let title = metadata
            .input
            .as_ref()
            .and_then(|input| {
                input
                    .user_prompt
                    .lines()
                    .find(|line| !line.trim().is_empty())
            })
            .unwrap_or(&metadata.workflow_id);
        let branch = tracker_branch_name_for_task(metadata.id, tracker_source.as_ref(), title);
        let base_branch =
            default_code_host(base)?.and_then(|code_host| code_host.config.base_branch);
        enqueue_task_delivery(
            base,
            metadata.id,
            step,
            QueueTaskDeliveryDestination::PullRequest {
                branch: Some(branch),
                base_branch,
            },
            metadata.status == TaskStatus::CompletedPendingDelivery,
        )
    } else {
        enqueue_task_delivery(
            base,
            metadata.id,
            step,
            QueueTaskDeliveryDestination::current_branch_default_push(),
            metadata.status == TaskStatus::CompletedPendingDelivery,
        )
    }
}

pub fn enqueue_task_pr(
    base: &Utf8Path,
    task_id: Uuid,
    step: impl Into<String>,
    branch: Option<String>,
    base_branch: Option<String>,
) -> Result<Uuid> {
    enqueue_task_delivery(
        base,
        task_id,
        step,
        QueueTaskDeliveryDestination::PullRequest {
            branch,
            base_branch,
        },
        false,
    )
}

fn validate_task_delivery_enqueue_request(
    base: &Utf8Path,
    queue_store: &QueueStore,
    task_id: Uuid,
) -> Result<TaskDeliveryState> {
    let run_store = ArtifactStore::find_from(base, task_id)
        .with_context(|| format!("task {task_id} is missing"))?;
    let metadata = run_store
        .read_metadata()
        .with_context(|| format!("reading task {task_id} metadata"))?;
    validate_task_delivery_metadata_basics(&metadata)?;
    let queue_items = queue_store.list_items_for_drain()?;
    let state = classify_task_delivery_for_metadata(&run_store, &metadata, &queue_items);
    match state {
        TaskDeliveryState::Ready | TaskDeliveryState::InFlight { .. } => Ok(state),
        TaskDeliveryState::Delivered { channel } => {
            bail!(
                "task {} is already delivered via {}",
                metadata.id,
                channel.label()
            )
        }
        TaskDeliveryState::Blocked {
            queue_item_id,
            status,
        } => {
            bail!(
                "task {} already has blocked delivery queue item {} ({:?})",
                metadata.id,
                queue_item_id,
                status
            )
        }
        TaskDeliveryState::NotRequired => {
            if matches!(metadata.kind, TaskKind::SubtaskGroup { .. }) {
                bail!("subtask group tasks cannot be applied before a parent final patch exists");
            }
            bail!(
                "task {} does not have a deliverable final.patch",
                metadata.id
            )
        }
        TaskDeliveryState::Problem(message) => {
            bail!("task {} delivery is invalid: {message}", metadata.id)
        }
    }
}

fn validate_task_delivery_metadata(patch: &Utf8Path, metadata: &TaskMetadata) -> Result<()> {
    validate_task_delivery_metadata_basics(metadata)?;
    if !final_patch_path_is_real(patch) {
        if matches!(metadata.kind, TaskKind::SubtaskGroup { .. }) {
            bail!("subtask group tasks cannot be applied before a parent final patch exists");
        }
        bail!(
            "task {} does not have a deliverable final.patch",
            metadata.id
        );
    }
    Ok(())
}

fn validate_task_delivery_metadata_basics(metadata: &TaskMetadata) -> Result<()> {
    if metadata.parent_subtask.is_some() {
        bail!("child subtask patches are applied through their parent task");
    }
    if matches!(metadata.kind, TaskKind::SubtaskGroup { .. }) {
        if !task_delivery_status_ready(metadata.status) {
            bail!("subtask group tasks can only be applied after all child subtasks complete");
        }
    } else if !task_delivery_status_ready(metadata.status) {
        bail!(
            "task {} is not ready for delivery (status {:?}); delivery requires a completed task",
            metadata.id,
            metadata.status
        );
    }
    validate_read_only_warning_delivery(metadata)?;
    Ok(())
}

fn validate_read_only_warning_delivery(metadata: &TaskMetadata) -> Result<()> {
    for step in &metadata.steps {
        if !step_has_read_only_mutation_warning(step) {
            continue;
        }
        let allowed = metadata
            .graph
            .as_ref()
            .and_then(|graph| graph.step(&step.id))
            .is_some_and(|graph_step| graph_step.allow_read_only_mutations);
        if !allowed {
            bail!(
                "task {} contains read-only mutation warnings for step '{}' but the recorded workflow graph does not allow read-only mutations",
                metadata.id,
                step.id
            );
        }
    }
    Ok(())
}

fn step_has_read_only_mutation_warning(step: &StepTaskMetadata) -> bool {
    step.auxiliary_artifacts.iter().any(|artifact| {
        artifact
            .label
            .starts_with(READONLY_WORKTREE_WARNING_FILE_PREFIX)
            || artifact
                .path
                .contains(READONLY_WORKTREE_WARNING_FILE_PREFIX)
    }) || step
        .warnings
        .iter()
        .any(|warning| warning.contains("modified git-visible files in the workflow worktree"))
}

fn task_delivery_step_warnings(base: &Utf8Path, task_id: Uuid) -> Result<Vec<String>> {
    let Ok(store) = ArtifactStore::find_from(base, task_id) else {
        return Ok(Vec::new());
    };
    let Ok(metadata) = store.read_metadata() else {
        return Ok(Vec::new());
    };
    let warnings = metadata
        .steps
        .into_iter()
        .flat_map(|step| step.warnings)
        .collect::<Vec<_>>();
    if warnings.is_empty() {
        return Ok(warnings);
    }
    let Ok(config) = load_validated_forgra_config(base) else {
        return Ok(warnings);
    };
    let warnings = match evaluate_codex_trust(base, &config) {
        Ok(evaluation) => filter_obsolete_trust_warnings(&warnings, |warning| {
            codex_trust_warning_is_obsolete(warning, &evaluation)
        }),
        Err(_error) => warnings,
    };
    let warnings = match crate::opencode_trust::evaluate_opencode_trust(base, &config) {
        Ok(evaluation) => filter_obsolete_trust_warnings(&warnings, |warning| {
            crate::opencode_trust::opencode_trust_warning_is_obsolete(warning, &evaluation)
        }),
        Err(_error) => warnings,
    };
    Ok(warnings)
}

fn filter_obsolete_trust_warnings(
    warnings: &[String],
    obsolete: impl Fn(&str) -> bool,
) -> Vec<String> {
    warnings
        .iter()
        .filter(|warning| !obsolete(warning.as_str()))
        .cloned()
        .collect()
}

pub fn enqueue_git_command(base: &Utf8Path, args: Vec<String>, queue_commit: bool) -> Result<Uuid> {
    enqueue_git_command_with_stage_all(base, args, queue_commit, false)
}

pub fn enqueue_git_command_with_stage_all(
    base: &Utf8Path,
    args: Vec<String>,
    queue_commit: bool,
    stage_all: bool,
) -> Result<Uuid> {
    let store = QueueStore::new(base.to_path_buf());
    store.ensure()?;
    let args = if args.is_empty() {
        vec!["status".to_owned()]
    } else {
        args
    };
    let class = classify_git_command(&args);
    if queue_commit || class != GitCommandClass::ReadOnly {
        enqueue_remote_sync(
            &store,
            format!("before git {}", redacted_command_line(&args)),
            true,
            QueueItemSource::System {
                reason: "git command".to_owned(),
            },
        )?;
    }
    let item = QueueItem::new(
        QueueItemKind::GitCommand {
            args,
            queue_commit,
            stage_all,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    write_queued_item(&store, item, "queued git command")
}

pub fn enqueue_selected_paths_commit(base: &Utf8Path, paths: Vec<String>) -> Result<Uuid> {
    if paths.is_empty() {
        bail!("no paths selected for commit");
    }
    let repo = GitRepo::require(base)?;
    let paths = repo.normalize_selected_paths(&paths)?;
    let store = QueueStore::new(base.to_path_buf());
    store.ensure()?;
    enqueue_remote_sync(
        &store,
        format!("before committing {} selected path(s)", paths.len()),
        true,
        QueueItemSource::System {
            reason: "selected paths commit".to_owned(),
        },
    )?;
    let item = QueueItem::new(
        QueueItemKind::SelectedPathsCommit { paths },
        QueueItemSource::User {
            label: "git panel".to_owned(),
        },
    );
    write_queued_item(&store, item, "queued selected-path commit")
}

fn enqueue_remote_sync(
    store: &QueueStore,
    reason: String,
    allow_dirty: bool,
    source: QueueItemSource,
) -> Result<Uuid> {
    let item = QueueItem::new(
        QueueItemKind::RemoteSync {
            reason,
            allow_dirty,
        },
        source,
    );
    write_queued_item(store, item, "queued remote sync")
}

fn write_queued_item(store: &QueueStore, item: QueueItem, log: &str) -> Result<Uuid> {
    // Enqueue entry points initialize the store before taking the delivery lock.
    let id = item.id;
    store.persist_item(&item)?;
    store.append_log_entry(id, log)?;
    Ok(id)
}

pub fn parse_git_queue_command(args: Vec<String>) -> ParsedGitQueueCommand {
    let mut queue_commit = false;
    let mut stage_all = false;
    let mut git_args = Vec::new();
    let command_is_commit = args.first().is_some_and(|arg| arg == "commit");
    let mut after_double_dash = false;
    let mut previous_consumes_value = false;
    for arg in args {
        if previous_consumes_value {
            previous_consumes_value = false;
            git_args.push(arg);
            continue;
        }
        if arg == "--queue-commit" {
            queue_commit = true;
        } else if command_is_commit && !after_double_dash && arg == "--stage-all" {
            stage_all = true;
        } else {
            if command_is_commit && matches!(arg.as_str(), "-m" | "--message" | "-F" | "--file") {
                previous_consumes_value = true;
            }
            if arg == "--" {
                after_double_dash = true;
            }
            git_args.push(arg);
        }
    }
    if git_args.is_empty() {
        git_args.push("status".to_owned());
    }
    ParsedGitQueueCommand {
        args: git_args,
        queue_commit,
        stage_all,
    }
}

pub fn classify_git_command(args: &[String]) -> GitCommandClass {
    if args.is_empty() || is_readonly_git_command(args) {
        GitCommandClass::ReadOnly
    } else if is_high_risk_git_command(args) {
        GitCommandClass::HighRisk
    } else {
        GitCommandClass::Mutating
    }
}

fn is_readonly_git_command(args: &[String]) -> bool {
    let Some(command) = args.first().map(String::as_str) else {
        return true;
    };
    match command {
        "status" | "diff" | "show" | "log" | "blame" | "grep" | "ls-files" | "rev-parse" => true,
        "branch" => readonly_branch_command(args),
        "config" => readonly_config_command(args),
        "remote" => readonly_remote_command(args),
        "worktree" => readonly_worktree_command(args),
        _ => false,
    }
}

fn readonly_branch_command(args: &[String]) -> bool {
    args.len() == 1
        || args.iter().skip(1).all(|arg| {
            matches!(
                arg.as_str(),
                "-a" | "--all" | "-r" | "--remotes" | "-v" | "-vv"
            )
        })
}

fn readonly_config_command(args: &[String]) -> bool {
    !config_has_write(args)
        && args
            .iter()
            .skip(1)
            .any(|arg| is_config_read_mode(arg.as_str()))
}

fn readonly_remote_command(args: &[String]) -> bool {
    match args.get(1).map(String::as_str) {
        None => true,
        Some("-v" | "--verbose") => args.len() == 2,
        Some("show" | "get-url") => true,
        _ => false,
    }
}

fn readonly_worktree_command(args: &[String]) -> bool {
    args.get(1)
        .is_some_and(|arg| matches!(arg.as_str(), "list"))
}

fn is_high_risk_git_command(args: &[String]) -> bool {
    let Some(command) = args.first().map(String::as_str) else {
        return false;
    };
    match command {
        "checkout" => high_risk_checkout_command(args),
        "config" => config_has_write(args),
        "reset" => args.iter().any(|arg| arg == "--hard"),
        "restore" => restore_has_pathspec(args),
        "rm" => true,
        "update-ref" => true,
        "worktree" => args
            .get(1)
            .is_some_and(|_| !readonly_worktree_command(args)),
        "remote" => !readonly_remote_command(args),
        "clean" => args.iter().skip(1).any(|arg| clean_arg_forces(arg)),
        "branch" => args.iter().any(|arg| branch_arg_deletes(arg)),
        "push" => args
            .iter()
            .any(|arg| push_arg_forces(arg) || arg.starts_with('+')),
        _ => false,
    }
}

fn high_risk_checkout_command(args: &[String]) -> bool {
    let mut after_double_dash = false;
    let mut previous_consumes_value = false;
    for arg in args.iter().skip(1).map(String::as_str) {
        if previous_consumes_value {
            previous_consumes_value = false;
            continue;
        }
        if after_double_dash {
            return true;
        }
        match arg {
            "--" => after_double_dash = true,
            "-f" | "--force" | "-B" | "--orphan" => return true,
            _ if arg.starts_with("--orphan=")
                || checkout_short_option_cluster_is_high_risk(arg) =>
            {
                return true;
            }
            "--pathspec-from-file" => return true,
            "-b" | "--branch" | "--conflict" => {
                previous_consumes_value = true;
            }
            _ if arg.starts_with("--branch=")
                || arg.starts_with("--conflict=")
                || short_option_has_inline_value(arg, "-b") => {}
            _ if arg.starts_with("--pathspec-from-file=") => return true,
            _ if arg.starts_with('-') => {}
            _ if checkout_bare_token_is_path_like(arg) => return true,
            _ => {}
        }
    }
    false
}

fn checkout_bare_token_is_path_like(arg: &str) -> bool {
    matches!(arg, "." | "..") || arg.contains('/') || arg.contains('\\')
}

fn checkout_short_option_cluster_is_high_risk(arg: &str) -> bool {
    if !arg.starts_with('-') || arg.starts_with("--") {
        return false;
    }
    for option in arg.chars().skip(1) {
        match option {
            'f' | 'B' => return true,
            'b' => return false,
            _ => {}
        }
    }
    false
}

fn restore_has_pathspec(args: &[String]) -> bool {
    let mut after_double_dash = false;
    let mut previous_consumes_value = false;
    for arg in args.iter().skip(1).map(String::as_str) {
        if previous_consumes_value {
            previous_consumes_value = false;
            continue;
        }
        if after_double_dash {
            return true;
        }
        match arg {
            "--" => after_double_dash = true,
            "--pathspec-from-file" => return true,
            "-s" | "--source" | "--conflict" => {
                previous_consumes_value = true;
            }
            _ if arg.starts_with("--source=")
                || arg.starts_with("--conflict=")
                || short_option_has_inline_value(arg, "-s") => {}
            _ if arg.starts_with("--pathspec-from-file=") => return true,
            _ if arg.starts_with('-') => {}
            _ => return true,
        }
    }
    false
}

fn config_has_write(args: &[String]) -> bool {
    let has_read_mode = args
        .iter()
        .skip(1)
        .any(|arg| is_config_read_mode(arg.as_str()));
    if args
        .iter()
        .skip(1)
        .any(|arg| is_config_write_mode(arg.as_str()))
    {
        return true;
    }
    let positional = config_positional_args(args);
    !has_read_mode && (positional.first() == Some(&"edit") || positional.len() >= 2)
}

fn config_positional_args(args: &[String]) -> Vec<&str> {
    let mut positional = Vec::new();
    let mut previous_consumes_value = false;
    for arg in args.iter().skip(1).map(String::as_str) {
        if previous_consumes_value {
            previous_consumes_value = false;
            continue;
        }
        if config_option_consumes_value(arg) {
            previous_consumes_value = !option_has_inline_value(arg);
            continue;
        }
        if is_config_scope_or_display_option(arg)
            || is_config_read_mode(arg)
            || is_config_write_mode(arg)
            || arg == "--"
        {
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        positional.push(arg);
    }
    positional
}

fn is_config_read_mode(arg: &str) -> bool {
    matches!(
        arg,
        "--get" | "--get-all" | "--get-regexp" | "--get-urlmatch" | "--list" | "-l"
    )
}

fn is_config_write_mode(arg: &str) -> bool {
    matches!(
        arg,
        "--unset"
            | "--unset-all"
            | "--add"
            | "--replace-all"
            | "--rename-section"
            | "--remove-section"
            | "--edit"
            | "-e"
            | "--set"
            | "--set-all"
    )
}

fn config_option_consumes_value(arg: &str) -> bool {
    matches!(arg, "--file" | "-f" | "--blob" | "--type" | "--default")
        || arg.starts_with("--file=")
        || arg.starts_with("--blob=")
        || arg.starts_with("--type=")
        || arg.starts_with("--default=")
}

fn is_config_scope_or_display_option(arg: &str) -> bool {
    matches!(
        arg,
        "--global"
            | "--system"
            | "--local"
            | "--worktree"
            | "--show-origin"
            | "--show-scope"
            | "--name-only"
            | "--includes"
            | "--null"
            | "-z"
            | "--fixed-value"
            | "--regexp"
            | "--path"
    )
}

fn clean_arg_forces(arg: &str) -> bool {
    arg == "--force" || short_option_contains_flag(arg, 'f')
}

fn branch_arg_deletes(arg: &str) -> bool {
    matches!(arg, "--delete")
        || short_option_contains_flag(arg, 'd')
        || short_option_contains_flag(arg, 'D')
}

fn push_arg_forces(arg: &str) -> bool {
    arg == "--force"
        || arg.starts_with("--force=")
        || arg.starts_with("--force-with-lease")
        || short_option_contains_flag(arg, 'f')
}

fn short_option_contains_flag(arg: &str, flag: char) -> bool {
    arg.starts_with('-') && !arg.starts_with("--") && arg.chars().skip(1).any(|ch| ch == flag)
}

fn short_option_has_inline_value(arg: &str, option: &str) -> bool {
    arg.starts_with(option) && arg.len() > option.len()
}

fn option_has_inline_value(arg: &str) -> bool {
    arg.contains('=') || short_option_has_inline_value(arg, "-f")
}

struct TaskDeliveryRehearsal {
    base_head: String,
    worktree_path: Utf8PathBuf,
    rehearsed_patch_path: Utf8PathBuf,
    commit_message: QueueCommitMessage,
}

struct StartedReplayPatch {
    path: Utf8PathBuf,
    text: String,
    touched_paths: BTreeSet<String>,
}

struct TaskPullRequestPublishContext<'a> {
    store: &'a ArtifactStore,
    metadata: &'a mut TaskMetadata,
    rehearsal: &'a TaskDeliveryRehearsal,
    requested_branch: Option<String>,
    requested_base_branch: Option<String>,
}

struct TaskBranchPublishContext<'a> {
    store: &'a ArtifactStore,
    metadata: &'a mut TaskMetadata,
    rehearsal: &'a TaskDeliveryRehearsal,
    push: bool,
}

enum TaskDeliveryRehearsalOutcome {
    Ready(TaskDeliveryRehearsal),
    TestsFailed(RunTestsResult),
    StaleTargetHead { expected: String, actual: String },
}

enum TaskDeliveryTargetReplayOutcome {
    Applied,
    StaleTargetHead { expected: String, actual: String },
}

struct TaskDeliveryContext {
    store: ArtifactStore,
    metadata: TaskMetadata,
    repo: GitRepo,
}

struct TaskDeliveryRehearsalContext {
    store: ArtifactStore,
    metadata: TaskMetadata,
    repo: GitRepo,
    patch_path: Utf8PathBuf,
    touched_paths: BTreeSet<String>,
    config: ForgraConfig,
    source: String,
}

enum TaskDeliveryFinishOutcome {
    Completed,
    StaleTargetHead {
        expected: String,
        actual: String,
        context: &'static str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
enum DirectConflictOperation {
    Rebase,
    Merge,
    CherryPick,
    Revert,
    Am,
    ApplyThreeWay,
}

impl DirectConflictOperation {
    fn identity(self, repo: &GitRepo) -> Result<Option<String>> {
        use sha2::{Digest, Sha256};
        let marker = match self {
            Self::Merge => "MERGE_HEAD",
            Self::CherryPick => "CHERRY_PICK_HEAD",
            Self::Revert => "REVERT_HEAD",
            Self::Rebase => "REBASE_HEAD",
            Self::Am => "rebase-apply/patch",
            Self::ApplyThreeWay => {
                // Plain apply has no operation ref. Its unmerged stages identify the patch inputs.
                let stages =
                    crate::git::run_git_bytes_at(&repo.root, ["ls-files", "--unmerged", "-z"])?;
                return Ok((!stages.is_empty()).then(|| format!("{:x}", Sha256::digest(stages))));
            }
        };
        let path = git_state_path(repo, marker)?;
        match fs::read(&path) {
            Ok(bytes) => Ok((!bytes.is_empty()).then(|| format!("{:x}", Sha256::digest(bytes)))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => {
                Err(error).with_context(|| format!("reading paused Git operation {path}"))
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Rebase => "rebase",
            Self::Merge => "merge",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Am => "git am",
            Self::ApplyThreeWay => "git apply --3way",
        }
    }

    fn continue_args(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Rebase => Some(&["-c", "core.editor=true", "rebase", "--continue"]),
            Self::Merge => Some(&["-c", "core.editor=true", "merge", "--continue"]),
            Self::CherryPick => Some(&["-c", "core.editor=true", "cherry-pick", "--continue"]),
            Self::Revert => Some(&["-c", "core.editor=true", "revert", "--continue"]),
            Self::Am => Some(&["-c", "core.editor=true", "am", "--continue"]),
            Self::ApplyThreeWay => None,
        }
    }
}

struct QueueConflictResolutionContext {
    title: String,
    scope: String,
    source: String,
    task_context: Option<ConflictTaskContext>,
    target_head: String,
    conflicts: Vec<String>,
    git_output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectRecoveryValidationPhase {
    BeforeContinue,
    AfterContinue,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectRecoveryScopeSnapshot {
    dirty_paths: BTreeMap<String, String>,
}

impl DirectRecoveryScopeSnapshot {
    fn capture(repo: &GitRepo, allowed_paths: &[String]) -> Result<Self> {
        let allowed = allowed_paths
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let status_entries = repo.dirty_status_entries()?;
        let mut dirty_paths = BTreeMap::new();
        for path in crate::git::status_entries_dirty_paths(&status_entries) {
            if allowed.contains(path.as_str()) || is_forgra_runtime_path(&path) {
                continue;
            }
            dirty_paths.insert(
                path.clone(),
                dirty_path_fingerprint(repo, &path, &status_entries)?,
            );
        }
        Ok(Self { dirty_paths })
    }

    fn contains_path(&self, path: &str) -> bool {
        self.dirty_paths.contains_key(path)
    }

    fn changed_paths(&self, repo: &GitRepo) -> Result<Vec<String>> {
        let status_entries = repo.dirty_status_entries()?;
        let mut changed = Vec::new();
        for (path, before) in &self.dirty_paths {
            let after = dirty_path_fingerprint(repo, path, &status_entries)?;
            if &after != before {
                changed.push(path.clone());
            }
        }
        Ok(changed)
    }
}

fn dirty_path_fingerprint(
    repo: &GitRepo,
    path: &str,
    status_entries: &[GitStatusEntry],
) -> Result<String> {
    use sha2::{Digest, Sha256};
    let entries = status_entries
        .iter()
        .filter(|entry| entry.touches_path(path))
        .map(|entry| (&entry.status, &entry.paths))
        .collect::<Vec<_>>();
    let cached_diff = git_path_output(repo, ["diff", "--cached", "--binary", "--", path])?;
    let worktree_diff = git_path_output(repo, ["diff", "--binary", "--", path])?;
    let index_entries = git_path_output(repo, ["ls-files", "--stage", "--", path])?;
    let worktree_path = repo.root.join(path);
    let worktree_hash = if worktree_path.is_file() {
        Some(
            git_path_output(repo, ["hash-object", "--", path])?
                .trim()
                .to_owned(),
        )
    } else {
        None
    };
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            entries,
            cached_diff,
            worktree_diff,
            index_entries,
            worktree_hash
        ))?)
    ))
}

#[cfg(test)]
type BeforeQueueItemExecutionHook = std::sync::Arc<dyn Fn(&QueueItem) + Send + Sync>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueExecutorOptions {
    pub remote_push_after_task_delivery: bool,
    pub stop_after_rework: bool,
}

pub struct QueueExecutor {
    store: QueueStore,
    adapters: HarnessAdapterMap,
    role_overrides: BTreeMap<HarnessRole, HarnessProfile>,
    github_api: Option<SharedGitHubApi>,
    options: QueueExecutorOptions,
    #[cfg(test)]
    before_execute_item: Option<BeforeQueueItemExecutionHook>,
}

impl QueueExecutor {
    pub fn new(base: Utf8PathBuf, adapters: HarnessAdapterMap) -> Self {
        Self {
            store: QueueStore::new(base),
            adapters,
            role_overrides: BTreeMap::new(),
            github_api: None,
            options: QueueExecutorOptions::default(),
            #[cfg(test)]
            before_execute_item: None,
        }
    }

    pub fn with_role_overrides(
        base: Utf8PathBuf,
        adapters: HarnessAdapterMap,
        role_overrides: BTreeMap<HarnessRole, HarnessProfile>,
    ) -> Self {
        Self {
            store: QueueStore::new(base),
            adapters,
            role_overrides,
            github_api: None,
            options: QueueExecutorOptions::default(),
            #[cfg(test)]
            before_execute_item: None,
        }
    }

    pub fn with_options(mut self, options: QueueExecutorOptions) -> Self {
        self.options = options;
        self
    }

    #[cfg(test)]
    pub fn with_github_api(mut self, api: SharedGitHubApi) -> Self {
        self.github_api = Some(api);
        self
    }

    #[cfg(test)]
    fn with_before_execute_item(
        mut self,
        hook: impl Fn(&QueueItem) + Send + Sync + 'static,
    ) -> Self {
        self.before_execute_item = Some(std::sync::Arc::new(hook));
        self
    }

    pub async fn drain(&self) -> Result<QueueDrainReport> {
        self.drain_while(|| true).await
    }

    pub(crate) async fn drain_while(
        &self,
        can_start: impl Fn() -> bool,
    ) -> Result<QueueDrainReport> {
        self.store.ensure()?;
        let acquired_lock = match QueueDrainLock::acquire(&self.store)? {
            QueueDrainLockAttempt::Acquired(acquired) => acquired,
            QueueDrainLockAttempt::Busy(busy) => {
                return Ok(QueueDrainReport {
                    busy: Some(busy),
                    ..QueueDrainReport::default()
                });
            }
        };
        let _drain_lock = acquired_lock.lock;
        self.store.list_items_for_drain()?;
        self.store.read_state()?;
        if acquired_lock.recovered_stale {
            self.store.recover_interrupted()?;
        }
        self.store.cleanup_completed_rehearsal_leases()?;
        let mut report = QueueDrainReport::default();
        loop {
            if self.store.read_state()?.paused {
                return Ok(report);
            }
            let items = self.store.list_items_for_drain()?;
            if items
                .iter()
                .any(|item| item.status == QueueItemStatus::Running)
            {
                report.blocked = items
                    .iter()
                    .find(|item| item.status == QueueItemStatus::Running)
                    .map(QueueBlockedItem::from_item);
                return Ok(report);
            }
            let mut item = match queue_drain_decision(&items) {
                QueueDrainDecision::Runnable(item) => item.clone(),
                QueueDrainDecision::Blocked(blocked) => {
                    report.blocked = Some(blocked);
                    return Ok(report);
                }
                QueueDrainDecision::Empty => return Ok(report),
            };

            // Check at the claim boundary, after queue I/O. An item already
            // running must always finish, even if the caller defers new work.
            if !can_start() {
                return Ok(report);
            }
            if matches!(
                item.kind,
                QueueItemKind::TaskDelivery { .. }
                    | QueueItemKind::RemotePush { .. }
                    | QueueItemKind::RemoteSync { .. }
                    | QueueItemKind::GitCommand {
                        queue_commit: true,
                        ..
                    }
            ) {
                crate::runtime_config::check_launch_harness_settings(&self.store.base)?;
            }
            {
                let _claim = self.store.acquire_task_delivery_enqueue_lock()?;
                let current = self.store.read_item(item.id)?;
                if current.status != item.status || current.updated_at != item.updated_at {
                    continue;
                }
                // Admission owns the task execution lock before checking Running.
                // Probe it under the claim lock so neither side can miss the other.
                if self.store.delivery_execution_busy(&current)? {
                    return Ok(report);
                }
                item = current;
                self.mark_running(&mut item)?;
            }
            #[cfg(test)]
            if let Some(hook) = &self.before_execute_item {
                hook(&item);
            }
            let execution = crate::git::with_queue_git_context(self.execute_item(&mut item)).await;
            let status = match execution {
                Ok(()) if item.status == QueueItemStatus::Cancelled => QueueItemStatus::Cancelled,
                Ok(()) if item.status == QueueItemStatus::Reworked => QueueItemStatus::Reworked,
                Ok(()) if item.status == QueueItemStatus::WaitingForUser => {
                    QueueItemStatus::WaitingForUser
                }
                Ok(()) => QueueItemStatus::Succeeded,
                Err(error) => {
                    let status = item.status;
                    if matches!(
                        status,
                        QueueItemStatus::Blocked
                            | QueueItemStatus::Conflict
                            | QueueItemStatus::ConfirmationRequired
                            | QueueItemStatus::WaitingForUser
                            | QueueItemStatus::Reworked
                    ) {
                        item.error.get_or_insert_with(|| format!("{error:#}"));
                        status
                    } else {
                        item.error = Some(format!("{error:#}"));
                        QueueItemStatus::Failed
                    }
                }
            };
            self.finish_item(&mut item, status)?;
            let reworked_task_id = if status == QueueItemStatus::Reworked {
                match &item.kind {
                    QueueItemKind::TaskDelivery { task_id, .. } => Some(*task_id),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(task_id) = reworked_task_id {
                report.reworked_task_ids.push(task_id);
            }
            report.processed += 1;
            if self.options.stop_after_rework && reworked_task_id.is_some() {
                return Ok(report);
            }
            if status.drain_state() == QueueDrainState::Blocked {
                report.blocked = Some(QueueBlockedItem::from_item(&item));
                return Ok(report);
            }
        }
    }

    fn record_delivery_push(&self, apply: &QueueItem, commit: &str) -> Result<()> {
        let QueueItemKind::TaskDelivery {
            task_id,
            destination,
            ..
        } = &apply.kind
        else {
            bail!("expected a task delivery");
        };
        let items = self.store.list_items_for_drain()?;
        if items.iter().any(|item| matches!(item.kind, QueueItemKind::RemotePush { task_id: id, apply_item_id, .. } if id == *task_id && apply_item_id == apply.id)) {
            return Ok(());
        }
        let enabled = destination.remote_push_after_current_branch_delivery(
            self.options.remote_push_after_task_delivery,
        );
        if !enabled {
            return Ok(());
        }
        let kind = QueueItemKind::RemotePush {
            task_id: *task_id,
            apply_item_id: apply.id,
            target: apply
                .task_delivery_rehearsal
                .as_ref()
                .and_then(|replay| replay.target_head_ref.as_deref())
                .map(|branch| RemotePushTarget::from_delivery(branch, commit))
                .context("missing delivery branch identity")?,
        };
        let push = QueueItem::new(
            kind,
            QueueItemSource::System {
                reason: format!("after delivering task {task_id}"),
            },
        );
        self.store.write_item(&push)?;
        self.store
            .append_log(push.id, "queued remote push for delivered commit")
    }

    fn mark_running(&self, item: &mut QueueItem) -> Result<()> {
        item.mark_running();
        self.store.write_item(item)?;
        self.store.append_log(item.id, "started")?;
        Ok(())
    }

    fn finish_item(&self, item: &mut QueueItem, status: QueueItemStatus) -> Result<()> {
        if matches!(
            status,
            QueueItemStatus::Succeeded | QueueItemStatus::Reworked
        ) {
            self.store.cleanup_conflict_resolution_lease(item, false)?;
        }
        item.mark_finished(status);
        self.store.write_item(item)?;
        self.store
            .append_log(item.id, format!("finished with status {status:?}"))?;
        Ok(())
    }

    async fn execute_item(&self, item: &mut QueueItem) -> Result<()> {
        match item.kind.clone() {
            QueueItemKind::RemoteSync {
                reason,
                allow_dirty,
            } => self.execute_remote_sync(item, &reason, allow_dirty).await,
            QueueItemKind::TaskDelivery {
                task_id,
                step,
                destination,
            } => {
                self.execute_task_delivery(item, task_id, &step, destination)
                    .await
            }
            QueueItemKind::GitCommand {
                args,
                queue_commit,
                stage_all,
            } => {
                self.execute_git_command(item, args, queue_commit, stage_all)
                    .await
            }
            QueueItemKind::SelectedPathsCommit { paths } => {
                self.execute_selected_paths_commit(item, paths).await
            }
            QueueItemKind::RemotePush { task_id, .. } => {
                self.execute_remote_push(item, task_id).await
            }
        }
    }

    async fn execute_remote_sync(
        &self,
        item: &mut QueueItem,
        reason: &str,
        allow_dirty: bool,
    ) -> Result<()> {
        self.set_phase(item, QueuePhase::RemoteSync)?;
        self.store
            .append_log(item.id, format!("remote sync reason: {reason}"))?;
        let repo = GitRepo::require(self.store.base())?;
        if self
            .try_continue_existing_direct_target_resolution(item, &repo, None)
            .await?
        {
            return Ok(());
        }
        self.set_phase(item, QueuePhase::CheckClean)?;
        if !repo.is_clean()? {
            if allow_dirty {
                let warning = "remote sync skipped because local changes are present".to_owned();
                item.warnings.push(warning.clone());
                self.store.append_log(item.id, warning)?;
                self.store.write_item(item)?;
                return Ok(());
            }
            item.status = QueueItemStatus::Blocked;
            item.error = Some(
                "worktree has uncommitted changes; resolve them before remote sync".to_owned(),
            );
            bail!("worktree has uncommitted changes");
        }

        let upstream = match run_git_checked_at(
            &repo.root,
            [
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        ) {
            Ok(output) => output.stdout.trim().to_owned(),
            Err(error) => {
                let warning = format!("no upstream configured; continuing locally ({error:#})");
                item.warnings.push(warning.clone());
                self.store.append_log(item.id, warning)?;
                self.store.write_item(item)?;
                return Ok(());
            }
        };
        if upstream.is_empty() {
            item.warnings
                .push("no upstream configured; continuing locally".to_owned());
            self.store.write_item(item)?;
            return Ok(());
        }

        let remote = upstream.split('/').next().unwrap_or("origin");
        self.set_phase(item, QueuePhase::Fetch)?;
        let fetch = run_git_checked_at(&repo.root, ["fetch", remote])?;
        self.log_git_output(item, &fetch)?;

        self.set_phase(item, QueuePhase::FastForward)?;
        let ff = run_git_raw_at(&repo.root, ["merge", "--ff-only", "@{upstream}"])?;
        self.log_git_output(item, &ff)?;
        if ff.success {
            return Ok(());
        }

        self.set_phase(item, QueuePhase::Rebase)?;
        let rebase = run_git_raw_at(&repo.root, ["rebase", "@{upstream}"])?;
        self.log_git_output(item, &rebase)?;
        if rebase.success {
            return Ok(());
        }
        if self
            .try_ai_recover_direct_target_conflict(
                item,
                &repo,
                None,
                "remote sync rebase",
                &rebase.stderr,
            )
            .await?
        {
            return Ok(());
        }
        item.status = QueueItemStatus::Conflict;
        item.error = Some(
            "remote rebase conflicted; fix conflicts manually, stage conflicted files, then retry"
                .to_owned(),
        );
        Err(anyhow!("remote rebase conflicted"))
    }

    async fn execute_remote_push(&self, item: &mut QueueItem, task_id: Uuid) -> Result<()> {
        self.set_phase(item, QueuePhase::Pushing)?;
        let store = self.task_delivery_store_or_block(item, task_id)?;
        let metadata = store.read_metadata()?;
        let QueueItemKind::RemotePush {
            apply_item_id,
            target,
            ..
        } = &item.kind
        else {
            bail!("expected a remote push");
        };
        let previous = metadata.previous_deliveries.iter().find(|delivery| {
            delivery.succeeded_items.contains(apply_item_id)
                && delivery.commit.sha == target.commit
                && delivery.commit.branch.is_none()
                && delivery.pull_request.is_none()
        });
        let current = metadata
            .git_commit
            .as_ref()
            .filter(|commit| commit.branch.is_none() && metadata.pull_request.is_none());
        let Some(commit) = previous.map(|delivery| &delivery.commit).or(current) else {
            let warning = format!(
                "remote push skipped because task {task_id} has no current-branch delivery (status {:?})",
                metadata.status
            );
            item.warnings.push(warning.clone());
            self.store.append_log(item.id, warning)?;
            self.store.write_item(item)?;
            return Ok(());
        };

        let repo = GitRepo::require(self.store.base())?;
        let QueueItemKind::RemotePush { target, .. } = &mut item.kind else {
            bail!("expected a remote push");
        };
        if let PushBranch::FromDelivery { source_ref } = &target.branch {
            target.branch = PushBranch::Resolved(
                RemoteBranch::for_delivery(&repo, source_ref)
                    .inspect_err(|_| item.status = QueueItemStatus::Blocked)?,
            );
        }
        let target = target.clone();
        self.store.write_item(item)?;
        let output = target
            .push(&repo, commit)
            .inspect_err(|_| item.status = QueueItemStatus::Blocked)?;
        self.log_git_output(item, &output)?;
        if !output.success {
            item.status = QueueItemStatus::Blocked;
            let detail = output
                .stderr
                .trim()
                .lines()
                .next()
                .or_else(|| output.stdout.trim().lines().next())
                .unwrap_or("git push failed");
            item.error = Some(format!("git push failed: {detail}"));
            bail!("git push failed");
        }
        Ok(())
    }

    async fn execute_task_delivery(
        &self,
        item: &mut QueueItem,
        task_id: Uuid,
        _step: &str,
        destination: QueueTaskDeliveryDestination,
    ) -> Result<()> {
        let Some(mut context) = self.load_task_delivery_context_or_skip(item, task_id)? else {
            return Ok(());
        };

        if matches!(
            destination,
            QueueTaskDeliveryDestination::CurrentBranch { .. }
        ) {
            self.require_task_delivery_target_cwd(item, &context.repo, &context.metadata)?;
            if let Err(error) = validate_task_delivery_metadata_basics(&context.metadata) {
                let message = format!("{error:#}");
                item.status = QueueItemStatus::Blocked;
                item.error = Some(message);
                self.store.write_item(item)?;
                return Err(error);
            }
            if self.recover_task_delivery_target_replay(
                item,
                &context.repo,
                &context.store,
                &context.metadata,
            )? {
                self.finalize_task_delivery_metadata(
                    item,
                    &context.repo,
                    &context.store,
                    &mut context.metadata,
                )?;
                return Ok(());
            }
        }

        let mut context = self.prepare_task_delivery_rehearsal_context(item, context)?;
        self.drive_task_delivery_rehearsal(item, &mut context, destination)
            .await
    }

    fn load_task_delivery_context_or_skip(
        &self,
        item: &mut QueueItem,
        task_id: Uuid,
    ) -> Result<Option<TaskDeliveryContext>> {
        let store = self.task_delivery_store_or_block(item, task_id)?;
        let metadata = store.read_metadata()?;
        if self.skip_already_delivered_task_delivery(item, &metadata)? {
            return Ok(None);
        }
        if self.skip_obsolete_task_delivery(item, &metadata)? {
            return Ok(None);
        }
        let repo = GitRepo::require(self.store.base())?;
        Ok(Some(TaskDeliveryContext {
            store,
            metadata,
            repo,
        }))
    }

    fn prepare_task_delivery_rehearsal_context(
        &self,
        item: &mut QueueItem,
        context: TaskDeliveryContext,
    ) -> Result<TaskDeliveryRehearsalContext> {
        let patch_path = self
            .store
            .resolved_patches_dir()
            .join(format!("{}.submitted.patch", item.id));
        // A retained conflict worktree belongs to the original submission, even across restarts.
        let retained_conflict = item
            .conflict_resolution
            .as_ref()
            .is_some_and(|conflict| conflict.pooled_worktree_path.is_some());
        let reuse_submission = retained_conflict && patch_path.try_exists()?;
        let final_patch = context.store.final_patch_path();
        let source_patch = if reuse_submission {
            &patch_path
        } else {
            &final_patch
        };
        self.validate_task_delivery_item(item, source_patch, &context.metadata)?;
        if !reuse_submission {
            let bytes = crate::artifacts::copy_file_atomic(source_patch, &patch_path)?;
            anyhow::ensure!(bytes > 0, "task delivery requires a non-empty final.patch");
        }
        let touched_paths = GitRepo::patch_touched_paths(&patch_path)?;
        let config = load_validated_forgra_config(&context.repo.root)?;
        let source = task_delivery_source(&context.metadata);
        Ok(TaskDeliveryRehearsalContext {
            store: context.store,
            metadata: context.metadata,
            repo: context.repo,
            patch_path,
            touched_paths,
            config,
            source,
        })
    }

    async fn drive_task_delivery_rehearsal(
        &self,
        item: &mut QueueItem,
        context: &mut TaskDeliveryRehearsalContext,
        destination: QueueTaskDeliveryDestination,
    ) -> Result<()> {
        let mut stale_retries = 0_usize;
        let mut attempt_count = 1_u32;

        loop {
            self.require_task_delivery_target_cwd(item, &context.repo, &context.metadata)?;
            self.ensure_clean_for_queue(item, &context.repo)?;
            let base_head = context.repo.head_sha()?;
            let rehearsal = match self
                .rehearse_or_resume_task_delivery(
                    item,
                    &context.repo,
                    &context.store,
                    &context.metadata,
                    &context.patch_path,
                    &context.touched_paths,
                    &context.config,
                    &context.source,
                    &base_head,
                    attempt_count,
                )
                .await
            {
                Ok(TaskDeliveryRehearsalOutcome::Ready(rehearsal)) => rehearsal,
                Ok(TaskDeliveryRehearsalOutcome::TestsFailed(tests)) => {
                    self.rework_run_after_queue_test_failure(
                        item,
                        &context.store,
                        &mut context.metadata,
                        &context.patch_path,
                        &tests,
                    )?;
                    return Ok(());
                }
                Ok(TaskDeliveryRehearsalOutcome::StaleTargetHead { expected, actual }) => {
                    self.retry_or_block_stale_task_delivery(
                        item,
                        &mut stale_retries,
                        &mut attempt_count,
                        expected,
                        actual,
                        destination.rehearsal_stale_context(),
                    )?;
                    continue;
                }
                Err(error) => {
                    self.record_task_delivery_driver_failure(item, &error)?;
                    return Err(error);
                }
            };

            self.require_task_delivery_target_cwd(item, &context.repo, &context.metadata)?;
            match self.finish_task_delivery(item, context, &destination, &rehearsal)? {
                TaskDeliveryFinishOutcome::Completed => return Ok(()),
                TaskDeliveryFinishOutcome::StaleTargetHead {
                    expected,
                    actual,
                    context,
                } => {
                    self.retry_or_block_stale_task_delivery(
                        item,
                        &mut stale_retries,
                        &mut attempt_count,
                        expected,
                        actual,
                        context,
                    )?;
                }
            }
        }
    }

    fn finish_task_delivery(
        &self,
        item: &mut QueueItem,
        context: &mut TaskDeliveryRehearsalContext,
        destination: &QueueTaskDeliveryDestination,
        rehearsal: &TaskDeliveryRehearsal,
    ) -> Result<TaskDeliveryFinishOutcome> {
        match destination {
            QueueTaskDeliveryDestination::CurrentBranch { .. } => {
                match self.apply_rehearsed_run_patch_to_target(item, &context.repo, rehearsal)? {
                    TaskDeliveryTargetReplayOutcome::Applied => {
                        self.finalize_task_delivery_metadata(
                            item,
                            &context.repo,
                            &context.store,
                            &mut context.metadata,
                        )?;
                        Ok(TaskDeliveryFinishOutcome::Completed)
                    }
                    TaskDeliveryTargetReplayOutcome::StaleTargetHead { expected, actual } => {
                        Ok(TaskDeliveryFinishOutcome::StaleTargetHead {
                            expected,
                            actual,
                            context: "final target replay",
                        })
                    }
                }
            }
            QueueTaskDeliveryDestination::TaskBranch { push } => {
                self.publish_rehearsal_as_task_branch(
                    item,
                    TaskBranchPublishContext {
                        store: &context.store,
                        metadata: &mut context.metadata,
                        rehearsal,
                        push: *push,
                    },
                )?;
                Ok(TaskDeliveryFinishOutcome::Completed)
            }
            QueueTaskDeliveryDestination::PullRequest {
                branch,
                base_branch,
            } => {
                self.publish_rehearsal_as_pull_request(
                    item,
                    &context.repo,
                    TaskPullRequestPublishContext {
                        store: &context.store,
                        metadata: &mut context.metadata,
                        rehearsal,
                        requested_branch: branch.clone(),
                        requested_base_branch: base_branch.clone(),
                    },
                )?;
                Ok(TaskDeliveryFinishOutcome::Completed)
            }
        }
    }

    fn record_task_delivery_driver_failure(
        &self,
        item: &mut QueueItem,
        error: &anyhow::Error,
    ) -> Result<()> {
        let failure = format!("{error:#}");
        self.record_task_delivery_rehearsal_failure(item, &failure)?;
        if item.conflict_resolution.is_some() {
            self.record_conflict_resolution_failure(item, &failure)?;
        }
        if !matches!(
            item.status,
            QueueItemStatus::Blocked | QueueItemStatus::Conflict | QueueItemStatus::Failed
        ) {
            item.status = QueueItemStatus::Blocked;
        }
        item.error.get_or_insert(failure);
        self.store.write_item(item)?;
        Ok(())
    }

    fn validate_pr_origin_push_repo(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        pr_repo: &GitHubRepo,
    ) -> Result<()> {
        let push_url = match run_git_at(&repo.root, ["remote", "get-url", "--push", "origin"]) {
            Ok(push_url) => push_url,
            Err(error) => {
                let message = format!("reading origin push URL failed: {error:#}");
                item.status = QueueItemStatus::Blocked;
                item.error = Some(message.clone());
                self.store.write_item(item)?;
                bail!("{message}");
            }
        };
        let Ok(origin_repo) = parse_github_remote_url(push_url.trim()) else {
            return Ok(());
        };
        if origin_repo == *pr_repo {
            return Ok(());
        }

        let message = format!(
            "PR delivery target repo {} does not match origin push repo {}; PR delivery pushes branches to origin",
            pr_repo.slug(),
            origin_repo.slug()
        );
        item.status = QueueItemStatus::Blocked;
        item.error = Some(message.clone());
        self.store.write_item(item)?;
        bail!("{message}");
    }

    fn publish_rehearsal_as_pull_request(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        ctx: TaskPullRequestPublishContext<'_>,
    ) -> Result<()> {
        let TaskPullRequestPublishContext {
            store,
            metadata,
            rehearsal,
            requested_branch,
            requested_base_branch,
        } = ctx;
        let code_host = default_code_host(&repo.root)?;
        let code_host_connector_id = code_host
            .as_ref()
            .map(|code_host| code_host.id.clone())
            .unwrap_or_else(|| crate::connectors::DEFAULT_GITHUB_CONNECTOR_ID.to_owned());
        let github_repo = match code_host.as_ref() {
            Some(code_host) => code_host.config.repo_or_infer(&repo.root)?,
            None => metadata
                .github_source
                .as_ref()
                .map(|source| Ok(source.repo.clone()))
                .unwrap_or_else(|| crate::github::infer_repo_from_origin(&repo.root))?,
        };
        self.validate_pr_origin_push_repo(item, repo, &github_repo)?;
        let configured_base_branch = code_host.and_then(|code_host| code_host.config.base_branch);
        let api = self.github_api()?;
        let base_branch =
            select_task_pr_base_branch(requested_base_branch, configured_base_branch, || {
                Ok(api.repository(&github_repo)?.default_branch)
            })?;
        let branch_title = metadata
            .input
            .as_ref()
            .and_then(|input| {
                input
                    .user_prompt
                    .lines()
                    .find(|line| !line.trim().is_empty())
            })
            .unwrap_or(&rehearsal.commit_message.subject);
        let tracker_source = metadata.tracker_source();
        let closing_issue = github_closing_issue_for_pr(
            tracker_source.as_ref(),
            metadata.github_source.as_ref(),
            &github_repo,
        );
        let branch = requested_branch.unwrap_or_else(|| {
            tracker_branch_name_for_task(metadata.id, tracker_source.as_ref(), branch_title)
        });

        self.set_phase(item, QueuePhase::RunningGit)?;
        let detach = run_git_checked_at(&rehearsal.worktree_path, ["checkout", "--detach", "HEAD"]);
        match detach {
            Ok(output) => self.log_git_output(item, &output)?,
            Err(error) => {
                item.status = QueueItemStatus::Blocked;
                item.error = Some(format!("detaching PR worktree failed: {error:#}"));
                return Err(error);
            }
        }
        let branch_repo = GitRepo {
            root: rehearsal.worktree_path.clone(),
        };
        self.set_phase(item, QueuePhase::Staging)?;
        branch_repo.stage_all()?;
        self.commit_prepared_message(item, &branch_repo, &rehearsal.commit_message)?;
        let branch_commit = branch_repo.head_sha()?;

        self.set_phase(item, QueuePhase::RunningGit)?;
        let refspec = format!("HEAD:refs/heads/{branch}");
        let push = run_git_raw_at(
            &rehearsal.worktree_path,
            ["push", "--force-with-lease", "origin", &refspec],
        )?;
        self.log_git_output(item, &push)?;
        if !push.success {
            item.status = QueueItemStatus::Blocked;
            item.error = Some(format!("git push failed: {}", push.stderr.trim()));
            bail!("git push failed");
        }

        let body = tracker_pr_body_with_github_closing_issue(
            metadata.id,
            rehearsal.commit_message.body.as_deref(),
            tracker_source.as_ref(),
            closing_issue.as_deref(),
        );
        let pr_branch = branch.clone();
        let pr_base_branch = base_branch.clone();
        let link = create_or_update_pull_request(
            self.store.base(),
            api.as_ref(),
            UpsertGitHubPullRequest {
                code_host_connector_id,
                task_id: metadata.id,
                repo: github_repo,
                branch,
                base_branch,
                title: rehearsal.commit_message.subject.clone(),
                body,
            },
        )?;
        metadata.git_commit = Some(TaskGitCommit {
            sha: branch_commit,
            subject: Some(rehearsal.commit_message.subject.clone()),
            branch: Some(pr_branch.clone()),
            committed_at: OffsetDateTime::now_utc(),
        });
        metadata.pull_request = Some(TaskPullRequest {
            url: link.url.clone(),
            number: link.number,
            branch: pr_branch,
            base_branch: Some(pr_base_branch),
            created_at: OffsetDateTime::now_utc(),
        });
        metadata.set_status(TaskStatus::Completed);
        store.write_runtime_metadata_preserving_user_fields_and_sync_parent_subtask(metadata)?;
        crate::checkout_gate::finish_item(self.store.base(), metadata, item.id, false)?;
        self.store
            .append_log(item.id, format!("GitHub PR #{}: {}", link.number, link.url))?;
        Ok(())
    }

    fn publish_rehearsal_as_task_branch(
        &self,
        item: &mut QueueItem,
        ctx: TaskBranchPublishContext<'_>,
    ) -> Result<()> {
        let TaskBranchPublishContext {
            store,
            metadata,
            rehearsal,
            push,
        } = ctx;
        let branch = generated_task_branch(metadata, &rehearsal.commit_message.subject);

        self.set_phase(item, QueuePhase::RunningGit)?;
        let detach = run_git_checked_at(&rehearsal.worktree_path, ["checkout", "--detach", "HEAD"]);
        match detach {
            Ok(output) => self.log_git_output(item, &output)?,
            Err(error) => {
                item.status = QueueItemStatus::Blocked;
                item.error = Some(format!("detaching task branch worktree failed: {error:#}"));
                return Err(error);
            }
        }
        let branch_repo = GitRepo {
            root: rehearsal.worktree_path.clone(),
        };
        self.set_phase(item, QueuePhase::Staging)?;
        branch_repo.stage_all()?;
        self.commit_prepared_message(item, &branch_repo, &rehearsal.commit_message)?;
        let branch_commit = branch_repo.head_sha()?;

        self.set_phase(item, QueuePhase::RunningGit)?;
        let update = run_git_raw_at(
            &rehearsal.worktree_path,
            ["branch", "--force", &branch, "HEAD"],
        )?;
        self.log_git_output(item, &update)?;
        if !update.success {
            item.status = QueueItemStatus::Blocked;
            item.error = Some(format!(
                "updating task branch failed: {}",
                update.stderr.trim()
            ));
            bail!("updating task branch failed");
        }

        if push {
            self.set_phase(item, QueuePhase::Pushing)?;
            let refspec = format!("HEAD:refs/heads/{branch}");
            let push = run_git_raw_at(
                &rehearsal.worktree_path,
                ["push", "--force-with-lease", "origin", &refspec],
            )?;
            self.log_git_output(item, &push)?;
            if !push.success {
                item.status = QueueItemStatus::Blocked;
                item.error = Some(format!("git push failed: {}", push.stderr.trim()));
                bail!("git push failed");
            }
        }

        metadata.git_commit = Some(TaskGitCommit {
            sha: branch_commit,
            subject: Some(rehearsal.commit_message.subject.clone()),
            branch: Some(branch.clone()),
            committed_at: OffsetDateTime::now_utc(),
        });
        metadata.pull_request = None;
        metadata.set_status(TaskStatus::Completed);
        store.write_runtime_metadata_preserving_user_fields_and_sync_parent_subtask(metadata)?;
        crate::checkout_gate::finish_item(self.store.base(), metadata, item.id, false)?;
        self.store
            .append_log(item.id, format!("task branch {branch} updated"))?;
        Ok(())
    }

    fn github_api(&self) -> Result<SharedGitHubApi> {
        self.github_api.clone().map_or_else(real_github_api, Ok)
    }

    async fn execute_git_command(
        &self,
        item: &mut QueueItem,
        args: Vec<String>,
        queue_commit: bool,
        stage_all: bool,
    ) -> Result<()> {
        if item.needs_confirmation() {
            item.status = QueueItemStatus::ConfirmationRequired;
            item.phase = QueuePhase::WaitingForConfirmation;
            item.error = Some("high-risk git command requires explicit confirmation".to_owned());
            bail!("high-risk git command requires explicit confirmation");
        }

        let repo = GitRepo::require(self.store.base())?;
        if queue_commit {
            crate::runtime_config::check_repo_launch_harness_settings(
                &repo.root,
                self.store.base(),
            )?;
        }
        if self
            .try_continue_existing_direct_target_resolution(item, &repo, Some(&args))
            .await?
        {
            self.finish_queue_commit_after_direct_recovery(item, &repo, &args, queue_commit)
                .await?;
            return Ok(());
        }
        if stage_all {
            self.set_phase(item, QueuePhase::Staging)?;
            repo.stage_all()?;
        }
        self.set_phase(item, QueuePhase::RunningGit)?;
        let output = run_git_raw_at(&repo.root, &args)?;
        self.log_git_output(item, &output)?;
        if !output.success {
            if self
                .try_ai_recover_direct_target_conflict(
                    item,
                    &repo,
                    Some(&args),
                    &format!("git {}", redacted_command_line(&args)),
                    &output.stderr,
                )
                .await?
            {
                self.finish_queue_commit_after_direct_recovery(item, &repo, &args, queue_commit)
                    .await?;
                return Ok(());
            }
            item.status = QueueItemStatus::Failed;
            item.error = Some(format!(
                "git command failed: {}",
                redact_secrets(output.stderr.trim())
            ));
            bail!("git command failed");
        }

        if queue_commit {
            self.set_phase(item, QueuePhase::Staging)?;
            repo.stage_all()?;
            let files = changed_or_staged_files(&repo)?;
            let source = format!("git command: git {}", redacted_command_line(&args));
            self.commit_staged_changes(item, &repo, &files, &source, None, true)
                .await?;
        }
        Ok(())
    }

    async fn execute_selected_paths_commit(
        &self,
        item: &mut QueueItem,
        paths: Vec<String>,
    ) -> Result<()> {
        let repo = GitRepo::require(self.store.base())?;
        crate::runtime_config::check_repo_launch_harness_settings(&repo.root, self.store.base())?;
        let paths = match repo.normalize_selected_paths(&paths) {
            Ok(paths) => paths,
            Err(error) => {
                self.block_selected_paths_commit(
                    item,
                    format!("selected-path commit has invalid selected paths: {error:#}"),
                )?;
                return Err(error);
            }
        };
        if let QueueItemKind::SelectedPathsCommit {
            paths: item_paths, ..
        } = &mut item.kind
            && *item_paths != paths
        {
            *item_paths = paths.clone();
            self.store.write_item(item)?;
        }

        let allowlist = paths.iter().cloned().collect::<BTreeSet<_>>();
        self.set_phase(item, QueuePhase::Staging)?;
        let staged = self.require_selected_staged_paths(item, &repo, &allowlist, false)?;
        let mut to_stage = paths.clone();
        if !staged.is_empty() {
            // Git add rejects paths already removed from the index and worktree.
            // Keep them in the allowlist, including the old side of a rename.
            let removed = run_git_at(
                &repo.root,
                [
                    "diff",
                    "--cached",
                    "--no-renames",
                    "--diff-filter=D",
                    "--name-only",
                    "-z",
                ],
            )?;
            let removed: BTreeSet<_> = removed.split_terminator('\0').collect();
            to_stage.retain(|path| {
                !removed.contains(path.as_str())
                    || !fs::symlink_metadata(repo.root.join(path))
                        .is_err_and(|error| error.kind() == ErrorKind::NotFound)
            });
        }
        if !to_stage.is_empty() {
            self.stage_paths_with_index_lock_retries(item, &repo, &to_stage)?;
        }
        self.require_selected_staged_paths(item, &repo, &allowlist, true)?;
        let config = load_validated_forgra_config(&repo.root)?;
        self.run_queue_tests(item, &repo, &config).await?;
        let staged = self.require_selected_staged_paths(item, &repo, &allowlist, true)?;
        let source = format!("selected paths: {}", paths.join(", "));
        let message = self
            .prepare_commit_message(
                item, &repo, &staged, &source, None, &config, &repo.root, &repo.root,
            )
            .await?;
        self.require_selected_staged_paths(item, &repo, &allowlist, true)?;
        self.commit_prepared_message(item, &repo, &message)
    }

    async fn try_ai_recover_direct_target_conflict(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        command_args: Option<&[String]>,
        source_label: &str,
        git_output: &str,
    ) -> Result<bool> {
        let conflicts = repo.conflicted_paths()?;
        if conflicts.is_empty() {
            return Ok(false);
        }
        let Some(operation) = direct_conflict_operation(repo, command_args)? else {
            return Ok(false);
        };

        let target_head = repo.head_sha()?;
        let scope = DirectRecoveryScopeSnapshot::capture(repo, &conflicts)?;
        item.ai_conflict_recovery_conflicted_paths = conflicts.clone();
        item.conflict_resolution = Some(QueueConflictResolutionMetadata {
            base_head: Some(target_head),
            attempt_count: 1,
            direct_target: Some(DirectTargetConflict {
                operation,
                identity: operation.identity(repo)?,
                scope,
            }),
            ..Default::default()
        });
        self.resolve_direct_target_conflict(item, repo, operation, source_label, git_output)
            .await?;
        Ok(true)
    }

    async fn resolve_direct_target_conflict(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        operation: DirectConflictOperation,
        source_label: &str,
        git_output: &str,
    ) -> Result<()> {
        let metadata = item
            .conflict_resolution
            .as_ref()
            .context("missing direct-target conflict state")?;
        let target_head = metadata
            .base_head
            .clone()
            .context("missing direct-target conflict HEAD")?;
        let conflicts = item.ai_conflict_recovery_conflicted_paths.clone();
        let pre_recovery_scope = metadata
            .direct_target
            .as_ref()
            .map(|d| d.scope.clone())
            .unwrap_or_default();
        self.set_phase(item, QueuePhase::ResolvingConflicts)?;
        if !self.consume_ai_conflict_recovery_attempt(item)? {
            self.mark_ai_conflict_recovery_failed(
                item,
                "AI conflict recovery was already attempted for this queue item",
            )?;
            bail!("AI conflict recovery was already attempted for this queue item");
        }
        let context = QueueConflictResolutionContext {
            title: format!(
                "Resolve the target worktree conflicts for queued {}.",
                operation.label()
            ),
            scope: "Only edit and stage the originally conflicted paths in the target worktree."
                .to_owned(),
            source: redact_secrets(source_label),
            task_context: None,
            target_head: target_head.clone(),
            conflicts: conflicts.clone(),
            git_output: redact_secrets(git_output),
        };
        self.run_queue_conflict_resolution_harness(item, repo, &repo.root, &repo.root, &context)
            .await?;
        self.finish_direct_target_conflict_recovery(
            item,
            repo,
            operation,
            &conflicts,
            Some(&target_head),
            Some(&pre_recovery_scope),
        )
    }

    async fn try_continue_existing_direct_target_resolution(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        command_args: Option<&[String]>,
    ) -> Result<bool> {
        if let Some(metadata) = item
            .conflict_resolution
            .as_ref()
            .filter(|m| m.direct_target.is_some() || m.question_answer.is_some())
        {
            let answered = metadata.question_answer.is_some();
            let operation = direct_conflict_operation(repo, command_args)?;
            let matches = match (operation, &metadata.direct_target) {
                (Some(operation), Some(saved)) if operation == saved.operation => {
                    // Staging a manual plain-apply resolution removes its unmerged stages.
                    (!answered && operation == DirectConflictOperation::ApplyThreeWay)
                        || (saved.identity.is_some() && operation.identity(repo)? == saved.identity)
                }
                _ => false,
            };
            let conflicts = item.ai_conflict_recovery_conflicted_paths.clone();
            if !matches
                || (command_args.is_none() && operation != Some(DirectConflictOperation::Rebase))
                || metadata.base_head.as_deref() != Some(repo.head_sha()?.as_str())
                || conflicts.is_empty()
                || repo
                    .conflicted_paths()?
                    .iter()
                    .any(|path| !conflicts.contains(path))
            {
                self.mark_ai_conflict_recovery_failed(
                    item,
                    "the paused target conflict no longer matches the saved operation",
                )?;
                bail!("the paused target conflict no longer matches the saved operation");
            }
            let saved = metadata
                .direct_target
                .as_ref()
                .expect("validated operation");
            if answered {
                let source = command_args
                    .map(|args| format!("git {}", redacted_command_line(args)))
                    .unwrap_or_else(|| "remote sync rebase".into());
                self.resolve_direct_target_conflict(
                    item,
                    repo,
                    saved.operation,
                    &source,
                    "Resuming the existing conflict after a user answer.",
                )
                .await?;
            } else {
                let scope = saved.scope.clone();
                let head = metadata.base_head.clone();
                self.finish_direct_target_conflict_recovery(
                    item,
                    repo,
                    saved.operation,
                    &conflicts,
                    head.as_deref(),
                    Some(&scope),
                )?;
            }
            return Ok(true);
        }
        if !item.ai_conflict_recovery_attempted {
            return Ok(false);
        }
        if self.try_complete_staged_apply_three_way_retry(item, repo, command_args)? {
            return Ok(true);
        }

        let Some(operation) = direct_conflict_operation(repo, command_args)? else {
            return Ok(false);
        };
        if operation == DirectConflictOperation::ApplyThreeWay {
            return Ok(false);
        }

        let conflicts = repo.conflicted_paths()?;
        if !conflicts.is_empty() {
            self.mark_ai_conflict_recovery_failed(
                item,
                &format!(
                    "{} still has unmerged paths: {}",
                    operation.label(),
                    conflicts.join(", ")
                ),
            )?;
            bail!("{} still has unmerged paths", operation.label());
        }

        let target_head = repo.head_sha()?;
        self.finish_direct_target_conflict_recovery(
            item,
            repo,
            operation,
            &[],
            Some(&target_head),
            None,
        )?;
        Ok(true)
    }

    fn try_complete_staged_apply_three_way_retry(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        command_args: Option<&[String]>,
    ) -> Result<bool> {
        if !item.ai_conflict_recovery_attempted
            || !command_args.is_some_and(is_plain_apply_three_way_command)
            || !repo.conflicted_paths()?.is_empty()
        {
            return Ok(false);
        }
        let staged =
            staged_original_conflict_paths(repo, &item.ai_conflict_recovery_conflicted_paths)?;
        if staged.is_empty() {
            return Ok(false);
        }
        self.set_phase(item, QueuePhase::ResolvingConflicts)?;
        self.store.append_log(
            item.id,
            "plain git apply --3way has staged resolutions and no unmerged paths; no continue command required",
        )?;
        Ok(true)
    }

    fn finish_direct_target_conflict_recovery(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        operation: DirectConflictOperation,
        original_conflicts: &[String],
        expected_head_before_continue: Option<&str>,
        pre_recovery_scope: Option<&DirectRecoveryScopeSnapshot>,
    ) -> Result<()> {
        self.set_phase(item, QueuePhase::ResolvingConflicts)?;
        if let Err(error) = validate_direct_target_recovery_scope(
            repo,
            operation,
            original_conflicts,
            pre_recovery_scope,
            DirectRecoveryValidationPhase::BeforeContinue,
        ) {
            self.mark_ai_conflict_recovery_failed(item, &format!("{error:#}"))?;
            return Err(error);
        }
        if let Some(expected_head) = expected_head_before_continue
            && let Err(error) = GitRepo::ensure_head_at(
                &repo.root,
                expected_head,
                "target worktree before conflict continuation",
            )
        {
            self.mark_ai_conflict_recovery_failed(item, &format!("{error:#}"))?;
            return Err(error);
        }

        if let Some(saved) = item
            .conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.direct_target.as_ref())
            && operation != DirectConflictOperation::ApplyThreeWay
            && (saved.identity.is_none() || operation.identity(repo)? != saved.identity)
        {
            self.mark_ai_conflict_recovery_failed(
                item,
                "the target Git operation changed before continuation",
            )?;
            bail!("the target Git operation changed before continuation");
        }
        let Some(args) = operation.continue_args() else {
            self.store.append_log(
                item.id,
                "plain git apply --3way recovery completed with staged resolutions",
            )?;
            return Ok(());
        };

        self.set_phase(item, QueuePhase::RunningGit)?;
        let output = crate::git::run_git_raw_with_env_at(
            &repo.root,
            args.iter().copied(),
            [("GIT_EDITOR", "true"), ("GIT_SEQUENCE_EDITOR", "true")],
        )?;
        self.log_git_output(item, &output)?;
        if !output.success {
            let failure = format!(
                "git {} --continue failed: {}",
                operation.label(),
                redact_secrets(output.stderr.trim())
            );
            self.mark_ai_conflict_recovery_failed(item, &failure)?;
            bail!("{failure}");
        }
        if let Err(error) = validate_direct_target_recovery_scope(
            repo,
            operation,
            original_conflicts,
            pre_recovery_scope,
            DirectRecoveryValidationPhase::AfterContinue,
        ) {
            self.mark_ai_conflict_recovery_failed(item, &format!("{error:#}"))?;
            return Err(error);
        }
        Ok(())
    }

    async fn finish_queue_commit_after_direct_recovery(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        args: &[String],
        queue_commit: bool,
    ) -> Result<()> {
        if !queue_commit {
            return Ok(());
        }

        let files = staged_files(repo)?;
        if files.is_empty() {
            if repo.is_clean()? {
                self.store.append_log(
                    item.id,
                    "queue-commit recovery completed with no staged changes remaining",
                )?;
                return Ok(());
            }
            item.status = QueueItemStatus::Blocked;
            item.error = Some(
                "queue-commit recovery left unstaged changes; stage or clean them before retry"
                    .to_owned(),
            );
            bail!("queue-commit recovery left unstaged changes");
        }

        let source = format!("git command: git {}", redacted_command_line(args));
        self.commit_staged_changes(item, repo, &files, &source, None, true)
            .await
    }

    fn validate_started_replay_patch(&self, item: &mut QueueItem) -> Result<StartedReplayPatch> {
        let Some(patch_path) = item
            .task_delivery_rehearsal
            .as_ref()
            .and_then(|metadata| metadata.rehearsed_patch_path.as_ref())
            .cloned()
        else {
            let message = "preserved rehearsed patch path is missing";
            self.block_started_task_delivery_recovery(item, message)?;
            bail!("{message}");
        };
        if !patch_path.is_file() {
            let message = format!("preserved rehearsed patch is missing: {patch_path}");
            self.block_started_task_delivery_recovery(item, &message)?;
            bail!("{message}");
        }
        let patch = match fs::read_to_string(&patch_path) {
            Ok(patch) => patch,
            Err(error) => {
                let message = format!("preserved rehearsed patch could not be read: {patch_path}");
                self.block_started_task_delivery_recovery(item, &message)?;
                return Err(error).with_context(|| message);
            }
        };
        if patch.trim().is_empty() {
            let message = format!("preserved rehearsed patch is blank: {patch_path}");
            self.block_started_task_delivery_recovery(item, &message)?;
            bail!("{message}");
        }
        let touched_paths = GitRepo::patch_touched_paths_from_text(&patch);
        if touched_paths.is_empty() {
            let message = format!(
                "preserved rehearsed patch is corrupt or truncated: no touched paths were found in {patch_path}"
            );
            self.block_started_task_delivery_recovery(item, &message)?;
            bail!("{message}");
        }
        Ok(StartedReplayPatch {
            path: patch_path,
            text: patch,
            touched_paths,
        })
    }

    fn validate_started_replay_base_head(&self, item: &mut QueueItem) -> Result<String> {
        let Some(base_head) = item
            .task_delivery_rehearsal
            .as_ref()
            .and_then(|metadata| metadata.base_head.as_ref())
            .filter(|base_head| !base_head.trim().is_empty())
            .cloned()
        else {
            let message = "recorded target base HEAD is missing";
            self.block_started_task_delivery_recovery(item, message)?;
            bail!("{message}");
        };
        Ok(base_head)
    }

    fn recover_task_delivery_target_replay(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
    ) -> Result<bool> {
        if !item
            .task_delivery_rehearsal
            .as_ref()
            .is_some_and(|metadata| metadata.target_replay_started)
        {
            return Ok(false);
        }
        let base_head = self.validate_started_replay_base_head(item)?;
        let source_ref = item
            .task_delivery_rehearsal
            .as_ref()
            .and_then(|r| r.target_head_ref.as_deref())
            .context("missing delivery branch identity")?;
        if run_git_at(&repo.root, ["rev-parse", "--symbolic-full-name", "HEAD"])?.trim()
            != source_ref
        {
            let reason = format!("restore the delivery checkout to {source_ref} before retrying");
            self.block_started_task_delivery_recovery(item, &reason)?;
            bail!("{reason}");
        }
        let replay = self.validate_started_replay_patch(item)?;
        if repo.is_clean()? {
            let actual_head = repo.head_sha()?;
            if actual_head == base_head {
                return Ok(false);
            }
            self.recover_committed_task_delivery_target_replay(
                item,
                repo,
                &base_head,
                &actual_head,
                &replay.text,
            )?;
            self.store.append_log(
                item.id,
                format!("recovered already-committed task delivery patch at {actual_head}"),
            )?;
            return Ok(true);
        }

        self.recover_dirty_task_delivery_target_replay(item, repo, store, metadata, replay)
    }

    fn recover_dirty_task_delivery_target_replay(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        replay: StartedReplayPatch,
    ) -> Result<bool> {
        if repo.is_clean()? {
            return Ok(false);
        }

        self.set_phase(item, QueuePhase::CheckClean)?;
        let changed_paths = repo.dirty_paths()?;
        let outside = changed_paths
            .iter()
            .filter(|path| !replay.touched_paths.contains(*path))
            .cloned()
            .collect::<Vec<_>>();
        if !outside.is_empty() {
            self.block_started_task_delivery_recovery(
                item,
                &format!(
                    "preserved rehearsed patch differs from the dirty target diff: dirty paths outside patch scope: {}",
                    outside.join(", ")
                ),
            )?;
            bail!("preserved rehearsed patch differs from the dirty target diff");
        }

        let reverse = run_git_raw_at(
            &repo.root,
            ["apply", "--reverse", "--check", replay.path.as_str()],
        )?;
        self.log_git_output(item, &reverse)?;
        if !reverse.success {
            self.block_started_task_delivery_recovery(
                item,
                &format!(
                    "preserved rehearsed patch failed reverse-check against the dirty target: {}",
                    redact_secrets(reverse.stderr.trim())
                ),
            )?;
            bail!("preserved rehearsed patch failed reverse-check against the dirty target");
        }

        let actual_patch =
            match self.with_index_lock_retries(item, "reading dirty task delivery diff", || {
                GitRepo::diff_binary_without_index_mutation(&repo.root)
            }) {
                Ok(patch) => patch,
                Err(error) => {
                    self.block_after_started_task_delivery_replay(
                        item,
                        "validating the already-applied patch",
                        &error,
                    )?;
                    return Err(error);
                }
            };
        if !patch_texts_match(&replay.text, &actual_patch) {
            self.block_started_task_delivery_recovery(
                item,
                "preserved rehearsed patch differs from the dirty target diff",
            )?;
            bail!("preserved rehearsed patch differs from the dirty target diff");
        }

        let message = self.task_delivery_recovery_commit_message(item, store, metadata)?;
        let paths = replay.touched_paths.into_iter().collect::<Vec<_>>();
        self.set_phase(item, QueuePhase::Staging)?;
        if let Err(error) = self.stage_paths_with_index_lock_retries(item, repo, &paths) {
            self.block_after_started_task_delivery_replay(
                item,
                "staging the already-applied patch",
                &error,
            )?;
            return Err(error);
        }
        if let Err(error) = self.commit_prepared_message(item, repo, &message) {
            self.block_after_started_task_delivery_replay(
                item,
                "committing the already-applied patch",
                &error,
            )?;
            return Err(error);
        }
        self.store
            .append_log(item.id, "recovered already-applied task delivery patch")?;
        Ok(true)
    }

    fn recover_committed_task_delivery_target_replay(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        base_head: &str,
        actual_head: &str,
        expected_patch: &str,
    ) -> Result<()> {
        self.set_phase(item, QueuePhase::CheckClean)?;
        let parents = match target_head_parent_shas(repo, actual_head) {
            Ok(parents) => parents,
            Err(error) => {
                self.block_started_task_delivery_recovery(
                    item,
                    &format!("target HEAD parents could not be read: {error:#}"),
                )?;
                return Err(error);
            }
        };
        if parents.len() != 1 {
            self.block_started_task_delivery_recovery(
                item,
                &format!(
                    "target HEAD {actual_head} has {} parent(s), expected exactly one parent {base_head}",
                    parents.len()
                ),
            )?;
            bail!("target HEAD does not have exactly one parent");
        }
        if parents[0] != base_head {
            self.block_started_task_delivery_recovery(
                item,
                &format!(
                    "target HEAD {actual_head} parent {} does not match recorded base HEAD {base_head}",
                    parents[0]
                ),
            )?;
            bail!("target HEAD is not a direct child of the recorded base HEAD");
        }

        let actual_patch = match run_git_at(
            &repo.root,
            ["diff", "--binary", base_head, actual_head, "--"],
        ) {
            Ok(patch) => patch,
            Err(error) => {
                self.block_started_task_delivery_recovery(
                    item,
                    &format!("committed target diff could not be read: {error:#}"),
                )?;
                return Err(error);
            }
        };
        if !patch_texts_match(expected_patch, &actual_patch) {
            self.block_started_task_delivery_recovery(
                item,
                "preserved rehearsed patch differs from the committed target diff",
            )?;
            bail!("preserved rehearsed patch differs from the committed target diff");
        }
        Ok(())
    }

    fn task_delivery_recovery_commit_message(
        &self,
        item: &mut QueueItem,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
    ) -> Result<QueueCommitMessage> {
        let message = if let Some(message) = item.generated_commit_message.clone() {
            normalize_commit_message(message)
        } else if let Some(message) = workflow_final_commit_message(store, metadata)? {
            normalize_commit_message(message)
        } else {
            item.status = QueueItemStatus::Blocked;
            item.error = Some(
                "task delivery target replay is already applied, but no commit message was persisted"
                    .to_owned(),
            );
            self.store.write_item(item)?;
            bail!("task delivery recovery cannot commit without a persisted commit message");
        }?;
        item.generated_commit_message = Some(message.clone());
        self.store.write_item(item)?;
        Ok(message)
    }

    fn finalize_task_delivery_metadata(
        &self,
        item: &QueueItem,
        repo: &GitRepo,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
    ) -> Result<()> {
        metadata.set_status(TaskStatus::Completed);
        let commit = task_delivery_head_commit(item, repo)?;
        self.record_delivery_push(item, &commit.sha)?;
        metadata.git_commit = Some(commit);
        metadata.pull_request = None;
        metadata.touch();
        store.write_runtime_metadata_preserving_user_fields_and_sync_parent_subtask(metadata)?;
        crate::checkout_gate::finish_item(self.store.base(), metadata, item.id, false)?;
        Ok(())
    }

    fn task_delivery_store_or_block(
        &self,
        item: &mut QueueItem,
        task_id: Uuid,
    ) -> Result<ArtifactStore> {
        match ArtifactStore::find_from(self.store.base(), task_id) {
            Ok(store) => Ok(store),
            Err(error) => {
                let message = format!("task {task_id} is missing: {error:#}");
                item.status = QueueItemStatus::Blocked;
                item.error = Some(message.clone());
                self.store.write_item(item)?;
                bail!("{message}");
            }
        }
    }

    fn validate_task_delivery_item(
        &self,
        item: &mut QueueItem,
        patch: &Utf8Path,
        metadata: &TaskMetadata,
    ) -> Result<()> {
        if let Err(error) = validate_task_delivery_metadata(patch, metadata) {
            let message = format!("{error:#}");
            item.status = QueueItemStatus::Blocked;
            item.error = Some(message);
            self.store.write_item(item)?;
            return Err(error);
        }
        Ok(())
    }

    fn require_task_delivery_target_cwd(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        metadata: &TaskMetadata,
    ) -> Result<Utf8PathBuf> {
        match existing_task_process_cwd(&repo.root, &metadata.target) {
            Ok(cwd) => Ok(cwd),
            Err(error) => {
                let message = format!("{error:#}");
                item.status = QueueItemStatus::Blocked;
                item.error = Some(message);
                self.store.write_item(item)?;
                Err(error)
            }
        }
    }

    fn skip_already_delivered_task_delivery(
        &self,
        item: &mut QueueItem,
        metadata: &TaskMetadata,
    ) -> Result<bool> {
        let Some(delivery) = DeliveryChannel::from_metadata(metadata) else {
            return Ok(false);
        };

        let warning = format!(
            "task {} is already delivered via {}; skipping duplicate queue item",
            metadata.id,
            delivery.label()
        );
        item.warnings.push(warning.clone());
        self.store.append_log(item.id, warning)?;
        self.store.write_item(item)?;
        Ok(true)
    }

    fn skip_obsolete_task_delivery(
        &self,
        item: &mut QueueItem,
        metadata: &TaskMetadata,
    ) -> Result<bool> {
        if task_delivery_status_ready(metadata.status) {
            return Ok(false);
        }
        let warning = format!(
            "task delivery skipped because task {} is not delivery-ready (status {:?})",
            metadata.id, metadata.status
        );
        item.warnings.push(warning.clone());
        item.mark_cancelled();
        self.store.append_log(item.id, warning)?;
        self.store.write_item(item)?;
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    async fn rehearse_or_resume_task_delivery(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        patch_path: &Utf8Path,
        touched_paths: &BTreeSet<String>,
        config: &ForgraConfig,
        source: &str,
        base_head: &str,
        attempt_count: u32,
    ) -> Result<TaskDeliveryRehearsalOutcome> {
        if let Some(outcome) = self
            .resume_task_delivery_conflict_rehearsal(
                item,
                repo,
                store,
                metadata,
                touched_paths,
                config,
                source,
                base_head,
                attempt_count,
            )
            .await?
        {
            return Ok(outcome);
        }

        self.rehearse_task_delivery(
            item,
            repo,
            store,
            metadata,
            patch_path,
            touched_paths,
            config,
            source,
            base_head,
            attempt_count,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn resume_task_delivery_conflict_rehearsal(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        touched_paths: &BTreeSet<String>,
        config: &ForgraConfig,
        source: &str,
        base_head: &str,
        attempt_count: u32,
    ) -> Result<Option<TaskDeliveryRehearsalOutcome>> {
        let Some(conflict) = item.conflict_resolution.as_ref() else {
            return Ok(None);
        };
        let Some(rehearsal_worktree) = conflict.pooled_worktree_path.clone() else {
            return Ok(None);
        };
        let Some(recorded_base_head) = conflict
            .base_head
            .as_deref()
            .filter(|base_head| !base_head.trim().is_empty())
        else {
            self.store.append_log(
                item.id,
                "preserved task delivery conflict is missing its base HEAD; retrying task delivery rehearsal",
            )?;
            self.store.cleanup_conflict_resolution_lease(item, true)?;
            return Ok(None);
        };
        if recorded_base_head != base_head {
            self.store.append_log(
                item.id,
                format!(
                    "preserved task delivery conflict base HEAD {recorded_base_head} is stale; current target HEAD is {base_head}; retrying task delivery rehearsal"
                ),
            )?;
            self.store.cleanup_conflict_resolution_lease(item, true)?;
            return Ok(None);
        }
        if !rehearsal_worktree.is_dir() {
            self.store.append_log(
                item.id,
                format!(
                    "preserved task delivery conflict worktree is missing: {rehearsal_worktree}; retrying task delivery rehearsal"
                ),
            )?;
            self.store.cleanup_conflict_resolution_lease(item, true)?;
            return Ok(None);
        }

        self.set_phase(item, QueuePhase::ResolvingConflicts)?;
        self.store.append_log(
            item.id,
            format!(
                "resuming task delivery conflict worktree: {rehearsal_worktree} at {base_head}"
            ),
        )?;
        if let Err(error) =
            GitRepo::ensure_head_at(&rehearsal_worktree, base_head, "retained conflict worktree")
        {
            let failure = format!("{error:#}");
            self.record_task_delivery_rehearsal_failure(item, &failure)?;
            self.record_conflict_resolution_failure(item, &failure)?;
            item.status = QueueItemStatus::Conflict;
            item.error = Some(AI_CONFLICT_RECOVERY_FAILED_ERROR.to_owned());
            self.store.write_item(item)?;
            return Err(error);
        }

        if item
            .conflict_resolution
            .as_ref()
            .and_then(|metadata| metadata.question_answer.as_deref())
            .is_some()
        {
            if !self.consume_ai_conflict_recovery_attempt(item)? {
                self.mark_ai_conflict_recovery_failed(
                    item,
                    "AI conflict recovery retry was already attempted after the user answer",
                )?;
                bail!("AI conflict recovery retry was already attempted after the user answer");
            }
            let mut conflicts = GitRepo::conflicted_paths_at(&rehearsal_worktree)?;
            for path in &item.ai_conflict_recovery_conflicted_paths {
                if !conflicts.contains(path) {
                    conflicts.push(path.clone());
                }
            }
            let rehearsal_process_cwd =
                mirrored_task_process_cwd(&repo.root, &rehearsal_worktree, &metadata.target)?;
            let context = QueueConflictResolutionContext {
                title: "Resume the git apply conflict resolution using the latest user answer."
                    .to_owned(),
                scope: "Only edit and stage paths touched by the queued task patch.".to_owned(),
                source: redact_secrets(source),
                task_context: Some(task_conflict_context(
                    store,
                    metadata,
                    metadata.runtime_graph().as_ref(),
                    touched_paths,
                    None,
                )),
                target_head: base_head.to_owned(),
                conflicts,
                git_output: "A prior conflict-resolution attempt requested intent clarification."
                    .to_owned(),
            };
            self.run_queue_conflict_resolution_harness(
                item,
                repo,
                &rehearsal_worktree,
                &rehearsal_process_cwd,
                &context,
            )
            .await?;
        }

        let remaining = GitRepo::conflicted_paths_at(&rehearsal_worktree)?;
        if !remaining.is_empty() {
            let failure = format!(
                "retained task delivery conflict worktree still has unmerged paths: {}",
                remaining.join(", ")
            );
            self.record_task_delivery_rehearsal_failure(item, &failure)?;
            self.record_conflict_resolution_failure(item, &failure)?;
            item.status = QueueItemStatus::Conflict;
            item.error = Some(AI_CONFLICT_RECOVERY_FAILED_ERROR.to_owned());
            self.store.write_item(item)?;
            bail!("retained task delivery conflict worktree still has unmerged paths");
        }

        let attempt_count = item
            .conflict_resolution
            .as_ref()
            .map_or(attempt_count, |metadata| {
                metadata.attempt_count.max(attempt_count)
            });
        self.finish_task_delivery_rehearsal_from_worktree(
            item,
            repo,
            store,
            metadata,
            rehearsal_worktree,
            touched_paths,
            config,
            source,
            base_head,
            attempt_count,
        )
        .await
        .map(Some)
    }

    #[allow(clippy::too_many_arguments)]
    async fn rehearse_task_delivery(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        patch_path: &Utf8Path,
        touched_paths: &BTreeSet<String>,
        config: &ForgraConfig,
        source: &str,
        base_head: &str,
        attempt_count: u32,
    ) -> Result<TaskDeliveryRehearsalOutcome> {
        self.set_phase(item, QueuePhase::ApplyingPatch)?;
        let step_id = queue_resolver_pool_step_id(item.id);
        let rehearsal_worktree =
            repo.acquire_resolver_worktree(metadata.id, &step_id, base_head)?;
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some(base_head.to_owned()),
            attempt_count,
            pooled_worktree_path: Some(rehearsal_worktree.clone()),
            rehearsed_patch_path: None,
            failure_reason: None,
            target_head_ref: None,
            target_replay_started: false,
        });
        item.conflict_resolution = None;
        self.store.write_item(item)?;
        self.store.append_log(
            item.id,
            format!("task delivery rehearsal worktree: {rehearsal_worktree} at {base_head}"),
        )?;
        let rehearsal_process_cwd =
            mirrored_task_process_cwd(&repo.root, &rehearsal_worktree, &metadata.target)?;

        let (apply, conflicts) = GitRepo::replay_patch_at(
            &rehearsal_worktree,
            base_head,
            ReplayPatch::File(patch_path),
            touched_paths,
        )?;
        self.log_git_output(item, &apply)?;
        if !apply.success {
            if conflicts.is_empty() {
                item.status = QueueItemStatus::Failed;
                item.error = Some(format!("patch did not apply: {}", apply.stderr.trim()));
                bail!("patch did not apply");
            }
            item.ai_conflict_recovery_conflicted_paths = conflicts.clone();
            item.conflict_resolution = Some(QueueConflictResolutionMetadata {
                base_head: Some(base_head.to_owned()),
                attempt_count,
                pooled_worktree_path: Some(rehearsal_worktree.clone()),
                resolved_patch_path: None,
                failure_reason: None,
                ..Default::default()
            });
            self.store.write_item(item)?;
            self.set_phase(item, QueuePhase::ResolvingConflicts)?;
            if !self.consume_ai_conflict_recovery_attempt(item)? {
                self.mark_ai_conflict_recovery_failed(
                    item,
                    "AI conflict recovery was already attempted for this queue item",
                )?;
                bail!("AI conflict recovery was already attempted for this queue item");
            }
            let task_patch_text = fs::read_to_string(patch_path).ok();
            let context = QueueConflictResolutionContext {
                title: "Resolve the git apply conflicts for this Forgra task.".to_owned(),
                scope: "Only edit and stage paths touched by the queued task patch.".to_owned(),
                source: redact_secrets(source),
                task_context: Some(task_conflict_context(
                    store,
                    metadata,
                    metadata.runtime_graph().as_ref(),
                    touched_paths,
                    task_patch_text.as_deref(),
                )),
                target_head: base_head.to_owned(),
                conflicts: conflicts.clone(),
                git_output: redact_secrets(&apply.stderr),
            };
            self.run_queue_conflict_resolution_harness(
                item,
                repo,
                &rehearsal_worktree,
                &rehearsal_process_cwd,
                &context,
            )
            .await?;
        }

        self.finish_task_delivery_rehearsal_from_worktree(
            item,
            repo,
            store,
            metadata,
            rehearsal_worktree,
            touched_paths,
            config,
            source,
            base_head,
            attempt_count,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn finish_task_delivery_rehearsal_from_worktree(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        rehearsal_worktree: Utf8PathBuf,
        touched_paths: &BTreeSet<String>,
        config: &ForgraConfig,
        source: &str,
        base_head: &str,
        attempt_count: u32,
    ) -> Result<TaskDeliveryRehearsalOutcome> {
        let rehearsal_process_cwd =
            mirrored_task_process_cwd(&repo.root, &rehearsal_worktree, &metadata.target)?;
        let remaining = GitRepo::conflicted_paths_at(&rehearsal_worktree)?;
        if !remaining.is_empty() {
            self.mark_ai_conflict_recovery_failed(
                item,
                &format!(
                    "conflicts remain after AI resolution attempt: {}",
                    remaining.join(", ")
                ),
            )?;
            bail!("conflicts remain after AI resolution attempt");
        }
        self.validate_task_delivery_rehearsal_worktree(
            item,
            &rehearsal_worktree,
            touched_paths,
            base_head,
            true,
        )?;

        let rehearsal_repo = GitRepo {
            root: rehearsal_worktree.clone(),
        };
        self.set_phase(item, QueuePhase::Staging)?;
        rehearsal_repo.stage_all()?;
        let tests = self
            .run_queue_tests_collect(item, &rehearsal_process_cwd, config)
            .await?;
        if !tests.passed {
            self.ensure_clean_for_queue(item, repo)?;
            let actual_head = repo.head_sha()?;
            if actual_head != base_head {
                return Ok(TaskDeliveryRehearsalOutcome::StaleTargetHead {
                    expected: base_head.to_owned(),
                    actual: actual_head,
                });
            }
            return Ok(TaskDeliveryRehearsalOutcome::TestsFailed(tests));
        }
        self.validate_task_delivery_rehearsal_worktree(
            item,
            &rehearsal_worktree,
            touched_paths,
            base_head,
            item.conflict_resolution.is_some(),
        )?;
        self.set_phase(item, QueuePhase::Staging)?;
        rehearsal_repo.stage_all()?;
        let files = changed_or_staged_files(&rehearsal_repo)?;
        let preferred_message = workflow_final_commit_message(store, metadata)?;
        let commit_message = self
            .prepare_commit_message(
                item,
                &rehearsal_repo,
                &files,
                source,
                preferred_message,
                config,
                &repo.root,
                &rehearsal_process_cwd,
            )
            .await?;

        let rehearsed_patch = GitRepo::diff_binary(&rehearsal_worktree)?;
        if rehearsed_patch.trim().is_empty() {
            item.status = QueueItemStatus::Failed;
            item.error = Some("rehearsed patch produced no diff".to_owned());
            bail!("rehearsed patch produced no diff");
        }
        let rehearsed_patch_path = self.store.rehearsed_patch_path(item.id, attempt_count);
        write_atomic_text(&rehearsed_patch_path, &rehearsed_patch)
            .with_context(|| format!("writing rehearsed queue patch {rehearsed_patch_path}"))?;
        if let Some(rehearsal) = item.task_delivery_rehearsal.as_mut() {
            rehearsal.rehearsed_patch_path = Some(rehearsed_patch_path.clone());
        }
        if let Some(conflict_resolution) = item.conflict_resolution.as_mut() {
            let resolved_patch_path = self.store.resolved_patch_path(item.id, attempt_count);
            write_atomic_text(&resolved_patch_path, &rehearsed_patch)
                .with_context(|| format!("writing resolved queue patch {resolved_patch_path}"))?;
            conflict_resolution.resolved_patch_path = Some(resolved_patch_path);
        }
        self.store.write_item(item)?;

        self.ensure_clean_for_queue(item, repo)?;
        let actual_head = repo.head_sha()?;
        if actual_head != base_head {
            return Ok(TaskDeliveryRehearsalOutcome::StaleTargetHead {
                expected: base_head.to_owned(),
                actual: actual_head,
            });
        }

        Ok(TaskDeliveryRehearsalOutcome::Ready(TaskDeliveryRehearsal {
            base_head: base_head.to_owned(),
            worktree_path: rehearsal_worktree,
            rehearsed_patch_path,
            commit_message,
        }))
    }

    fn validate_task_delivery_rehearsal_worktree(
        &self,
        item: &mut QueueItem,
        rehearsal_worktree: &Utf8Path,
        touched_paths: &BTreeSet<String>,
        base_head: &str,
        mark_conflict_failure: bool,
    ) -> Result<Vec<String>> {
        if let Err(error) =
            GitRepo::ensure_head_at(rehearsal_worktree, base_head, "rehearsal worktree")
        {
            if mark_conflict_failure {
                self.mark_ai_conflict_recovery_failed(item, &format!("{error:#}"))?;
            }
            return Err(error);
        }

        let changed_paths =
            match GitRepo::validate_changed_paths_in_scope(rehearsal_worktree, touched_paths) {
                Ok(changed_paths) => changed_paths,
                Err(error) => {
                    if mark_conflict_failure {
                        self.mark_ai_conflict_recovery_failed(item, &format!("{error:#}"))?;
                    }
                    return Err(error);
                }
            };
        if changed_paths.is_empty() {
            item.status = QueueItemStatus::Failed;
            item.error = Some("rehearsed patch produced no changes".to_owned());
            bail!("rehearsed patch produced no changes");
        }
        Ok(changed_paths)
    }

    fn apply_rehearsed_run_patch_to_target(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        rehearsal: &TaskDeliveryRehearsal,
    ) -> Result<TaskDeliveryTargetReplayOutcome> {
        self.ensure_clean_for_queue(item, repo)?;
        let actual_head = repo.head_sha()?;
        if actual_head != rehearsal.base_head {
            return Ok(TaskDeliveryTargetReplayOutcome::StaleTargetHead {
                expected: rehearsal.base_head.clone(),
                actual: actual_head,
            });
        }
        self.set_phase(item, QueuePhase::ApplyingPatch)?;
        if let Some(metadata) = item.task_delivery_rehearsal.as_mut() {
            metadata.target_head_ref = Some(
                run_git_at(&repo.root, ["rev-parse", "--symbolic-full-name", "HEAD"])?
                    .trim()
                    .to_owned(),
            );
            metadata.target_replay_started = true;
        }
        self.store.write_item(item)?;
        let output = GitRepo::apply_patch_clean_at(&repo.root, &rehearsal.rehearsed_patch_path)?;
        self.log_git_output(item, &output)?;
        if !output.success {
            item.status = QueueItemStatus::Blocked;
            item.error = Some(format!(
                "rehearsed patch did not apply cleanly to target: {}",
                redact_secrets(output.stderr.trim())
            ));
            bail!("rehearsed patch did not apply cleanly to target");
        }
        self.set_phase(item, QueuePhase::Staging)?;
        if let Err(error) = self.stage_all_with_index_lock_retries(item, repo) {
            self.block_after_started_task_delivery_replay(
                item,
                "staging the replayed patch",
                &error,
            )?;
            return Err(error);
        }
        if let Err(error) = self.commit_prepared_message(item, repo, &rehearsal.commit_message) {
            self.block_after_started_task_delivery_replay(
                item,
                "committing the replayed patch",
                &error,
            )?;
            return Err(error);
        }
        Ok(TaskDeliveryTargetReplayOutcome::Applied)
    }

    fn retry_or_block_stale_task_delivery(
        &self,
        item: &mut QueueItem,
        stale_retries: &mut usize,
        attempt_count: &mut u32,
        expected: String,
        actual: String,
        context: &str,
    ) -> Result<()> {
        let message = format!("target HEAD changed from {expected} to {actual} during {context}");
        if *stale_retries < QUEUE_RESOLVER_STALE_HEAD_RETRIES {
            self.store.append_log(
                item.id,
                format!("{message}; retrying task delivery rehearsal"),
            )?;
            self.store.cleanup_conflict_resolution_lease(item, true)?;
            *stale_retries += 1;
            *attempt_count += 1;
            return Ok(());
        }
        self.record_task_delivery_rehearsal_failure(item, &message)?;
        if item.conflict_resolution.is_some() {
            self.record_conflict_resolution_failure(item, &message)?;
        }
        item.status = QueueItemStatus::Blocked;
        item.error = Some(format!("{message}; retry limit exceeded"));
        self.store.write_item(item)?;
        bail!("{message}; retry limit exceeded")
    }

    fn record_conflict_resolution_failure(
        &self,
        item: &mut QueueItem,
        failure: &str,
    ) -> Result<()> {
        if let Some(conflict_resolution) = item.conflict_resolution.as_mut() {
            conflict_resolution.failure_reason = Some(failure.to_owned());
        }
        self.store
            .append_log(item.id, format!("conflict resolution failed: {failure}"))?;
        Ok(())
    }

    fn record_task_delivery_rehearsal_failure(
        &self,
        item: &mut QueueItem,
        failure: &str,
    ) -> Result<()> {
        if let Some(rehearsal) = item.task_delivery_rehearsal.as_mut() {
            rehearsal.failure_reason = Some(failure.to_owned());
        }
        self.store.append_log(
            item.id,
            format!("task delivery rehearsal failed: {failure}"),
        )?;
        Ok(())
    }

    fn consume_ai_conflict_recovery_attempt(&self, item: &mut QueueItem) -> Result<bool> {
        if item.ai_conflict_recovery_attempted {
            self.store.append_log(
                item.id,
                "AI conflict recovery already attempted for this queue item",
            )?;
            return Ok(false);
        }
        item.ai_conflict_recovery_attempted = true;
        self.store.write_item(item)?;
        self.store
            .append_log(item.id, "AI conflict recovery attempt started")?;
        Ok(true)
    }

    fn mark_ai_conflict_recovery_failed(&self, item: &mut QueueItem, failure: &str) -> Result<()> {
        if item.phase != QueuePhase::ResolvingConflicts {
            self.set_phase(item, QueuePhase::ResolvingConflicts)?;
        }
        if let Some(conflict_resolution) = item.conflict_resolution.as_mut() {
            conflict_resolution.failure_reason = Some(failure.to_owned());
            conflict_resolution.question_answer = None;
        }
        item.status = QueueItemStatus::Conflict;
        item.error = Some(AI_CONFLICT_RECOVERY_FAILED_ERROR.to_owned());
        self.store
            .append_log(item.id, format!("AI conflict recovery failed: {failure}"))?;
        self.store.write_item(item)?;
        Ok(())
    }

    async fn run_queue_conflict_resolution_harness(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        cwd: &Utf8Path,
        process_cwd: &Utf8Path,
        context: &QueueConflictResolutionContext,
    ) -> Result<()> {
        crate::runtime_config::check_repo_launch_harness_settings(&repo.root, self.store.base())?;
        let (model_catalog, _model_catalog_warning) = load_tui_model_catalog(&repo.root);
        let config = load_validated_forgra_config(&repo.root)?;
        let (config, _) = crate::opencode_trust::gate_repo_opencode_config(&repo.root, config)?;
        let project_environment =
            self.project_environment_for_config(process_cwd, &config, item.id)?;
        let profile = self.profile_for_role_or_default(
            &config,
            &model_catalog,
            HarnessRole::ConflictResolution,
        );
        let answer = item
            .conflict_resolution
            .as_ref()
            .and_then(|c| c.question_answer.as_deref());
        let (acp_recovery, clarification) = if profile.harness.is_acp() {
            let (recovery, clarification) = crate::harness_adapters::AcpRecovery::for_queue(
                self.store.logs_dir().join(format!("{}-acp.json", item.id)),
                answer,
            )?;
            (Some(recovery), clarification)
        } else {
            (None, answer.map(str::to_owned))
        };
        let source_context = context.source.clone()
            + &clarification
                .map(|answer| {
                    format!(
                        "\n\nLatest explicit user answer to the prior intent question:\n{answer}"
                    )
                })
                .unwrap_or_default();
        let prompt_values = conflict_resolution_prompt_values(
            cwd,
            ConflictResolutionPromptInput {
                title: &context.title,
                scope: &context.scope,
                source_context: Some(&source_context),
                task_context: context.task_context.as_ref(),
                target_head: &context.target_head,
                conflicted_paths: &context.conflicts,
                git_output: &context.git_output,
            },
        )?;
        let prompt = PromptCatalog::load_from_owner(&repo.root)?.render(
            "queue.conflict_resolution",
            item.prompt_snapshot.as_deref(),
            &prompt_values,
        )?;
        let schema = crate::structured_output::normalize_schema(serde_json::to_value(
            schema_for!(ConflictResolutionResult),
        )?)?;
        let codex_process_owner = CodexProcessPool::global()
            .acquire_owner_with_environment(process_cwd, project_environment.clone())?;
        let acp_logs = if acp_recovery.is_some() {
            HarnessExecutionOutput {
                selection: None,
                stdout_log_path: Some(
                    self.store
                        .logs_dir()
                        .join(format!("{}-acp.stdout", item.id)),
                ),
                transcript_log_path: Some(
                    self.store.logs_dir().join(format!("{}-acp.md", item.id)),
                ),
                ..Default::default()
            }
        } else {
            HarnessExecutionOutput::default()
        };
        let request = HarnessRequest {
            harness: profile.harness,
            harness_role: Some(HarnessRole::ConflictResolution),
            step_id: "queue_conflict_resolution".to_owned(),
            skill: None,
            skill_source: None,
            prompt: prompt.clone(),
            image_attachments: Vec::new(),
            cwd: process_cwd.to_path_buf(),
            output_schema: schema,
            output_format: StepArtifactFormat::Json,
            timeout: Duration::ZERO,
            mode: StepMode::Mutating,
            permission: PermissionPosture::WorkspaceWrite,
            options: profile.harness_options(),
            execution: HarnessExecution::new(
                HarnessExecutionControl::default(),
                acp_logs,
                HarnessExecutionWorkspace::new(
                    Some(codex_process_owner),
                    Some(cwd.to_path_buf()),
                    project_environment,
                )
                .with_catalog_root(&repo.root)
                .with_acp_recovery(acp_recovery)
                .with_prompt_snapshot(item.prompt_snapshot.clone()),
            ),
        };
        let execution = match crate::structured_output::execute_direct_v2::<
            ConflictResolutionResult,
            _,
        >(&self.adapters, request, &prompt, |resolution| {
            validate_conflict_resolution_contract(resolution, &context.conflicts)
                .map_err(anyhow::Error::msg)
        })
        .await
        {
            Ok(execution) => execution,
            Err(error) => {
                if let Some(q) =
                    error.downcast_ref::<crate::structured_output::PendingHarnessQuestion>()
                {
                    self.wait_for_conflict_answer(
                        item,
                        conflict_question_text(&q.question.first),
                        q.question
                            .remaining
                            .iter()
                            .map(conflict_question_text)
                            .collect(),
                    )?;
                    bail!("AI conflict recovery is waiting for a user answer");
                }
                let failure = if error.is::<crate::harness_adapters::LiveAcpPermissionRequired>() {
                    format!(
                        "This ACP permission requires live review. Resolve and stage the originally conflicted paths in {cwd}, leave the Git operation in place, then run 'forgra queue retry {}'.",
                        item.id
                    )
                } else {
                    format!("running git_conflict_resolution harness: {error:#}")
                };
                self.mark_ai_conflict_recovery_failed(item, &failure)?;
                return Err(anyhow!(failure));
            }
        };
        self.store.append_log(item.id, execution.response.stdout)?;
        if !execution.response.stderr.trim().is_empty() {
            self.store.append_log(item.id, execution.response.stderr)?;
        }
        let resolution = execution.parsed;
        if !resolution.resolved {
            if let Some(blocker) = resolution.blocker.as_ref()
                && blocker.kind == ConflictBlockerKind::IntentAmbiguity
            {
                let question = blocker
                    .question
                    .as_deref()
                    .expect("validated intent ambiguity question")
                    .trim()
                    .to_owned();
                self.wait_for_conflict_answer(item, question, VecDeque::new())?;
                bail!("AI conflict recovery is waiting for a user answer");
            }
            let failure = format!(
                "conflict-resolution harness reported unresolved conflicts: {}",
                resolution.summary
            );
            self.mark_ai_conflict_recovery_failed(item, &failure)?;
            bail!("{failure}");
        }
        if let Some(metadata) = item.conflict_resolution.as_mut() {
            metadata.pending_question = None;
            metadata.question_answer = None;
        }
        item.error = None;
        Ok(())
    }

    fn wait_for_conflict_answer(
        &self,
        item: &mut QueueItem,
        question: String,
        remaining: VecDeque<String>,
    ) -> Result<()> {
        let metadata = item
            .conflict_resolution
            .as_mut()
            .context("missing conflict-resolution state")?;
        metadata.pending_question = Some(question.clone());
        metadata.remaining_questions = remaining;
        metadata.prior_answers.clear();
        metadata.question_answer = None;
        metadata.failure_reason = None;
        item.status = QueueItemStatus::WaitingForUser;
        item.phase = QueuePhase::WaitingForUser;
        item.error = Some(question.clone());
        self.store.append_log(
            item.id,
            format!("AI conflict recovery is waiting for user: {question}"),
        )?;
        self.store.write_item(item)
    }

    fn rework_run_after_queue_test_failure(
        &self,
        item: &mut QueueItem,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        submitted_patch: &Utf8Path,
        tests: &RunTestsResult,
    ) -> Result<()> {
        self.store.append_log(
            item.id,
            "queue tests failed during task delivery rehearsal; target was not changed",
        )?;
        if let Some(QueueTestFailureClassification::Infrastructure { reason }) =
            classify_queue_test_failure(tests)
        {
            let message = format!(
                "queue tests failed due to infrastructure/tooling: {reason}; target was not changed. Fix the queue test environment, then retry this queue item."
            );
            item.status = QueueItemStatus::Blocked;
            item.error = Some(message.clone());
            self.store.write_item(item)?;
            self.store.append_log(item.id, &message)?;
            bail!("{message}");
        }

        match prepare_queue_test_rework(store, metadata, submitted_patch, tests) {
            Ok(rework) => {
                item.status = QueueItemStatus::Reworked;
                item.error = Some(format!(
                    "queue tests failed; task {} queued for rework from step '{}'",
                    metadata.id, rework.implement_step
                ));
                self.store.append_log(
                    item.id,
                    format!(
                        "task {} queued for rework: tests '{}' -> implement '{}'",
                        metadata.id, rework.tests_step, rework.implement_step
                    ),
                )?;
                self.store.write_item(item)?;
                Ok(())
            }
            Err(error) => {
                item.status = QueueItemStatus::Blocked;
                item.error = Some(format!(
                    "queue tests failed but task could not be queued for rework: {error:#}"
                ));
                Err(error)
            }
        }
    }

    async fn commit_staged_changes(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        files: &[String],
        source: &str,
        preferred_message: Option<QueueCommitMessage>,
        run_tests: bool,
    ) -> Result<()> {
        let config = load_validated_forgra_config(&repo.root)?;
        if run_tests {
            self.run_queue_tests(item, repo, &config).await?;
        }
        let message = self
            .prepare_commit_message(
                item,
                repo,
                files,
                source,
                preferred_message,
                &config,
                &repo.root,
                &repo.root,
            )
            .await?;
        self.commit_prepared_message(item, repo, &message)
    }

    #[allow(clippy::too_many_arguments)]
    async fn prepare_commit_message(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        files: &[String],
        source: &str,
        preferred_message: Option<QueueCommitMessage>,
        config: &ForgraConfig,
        config_root: &Utf8Path,
        process_cwd: &Utf8Path,
    ) -> Result<QueueCommitMessage> {
        let message = match preferred_message {
            Some(message) => match normalize_commit_message(message) {
                Ok(message) => {
                    self.store
                        .append_log(item.id, "using workflow-provided commit message")?;
                    message
                }
                Err(error) => {
                    self.store.append_log(
                        item.id,
                        format!("workflow commit message invalid; repairing: {error:#}"),
                    )?;
                    self.generate_commit_message(
                        item,
                        repo,
                        files,
                        source,
                        config,
                        config_root,
                        process_cwd,
                    )
                    .await?
                }
            },
            None => {
                self.generate_commit_message(
                    item,
                    repo,
                    files,
                    source,
                    config,
                    config_root,
                    process_cwd,
                )
                .await?
            }
        };
        item.generated_commit_message = Some(message.clone());
        self.store.write_item(item)?;
        Ok(message)
    }

    fn commit_prepared_message(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        message: &QueueCommitMessage,
    ) -> Result<()> {
        self.set_phase(item, QueuePhase::Committing)?;
        let output = self.with_index_lock_retries(item, "git commit", || {
            repo.commit(&message.subject, message.body.as_deref())
        });
        match output {
            Ok(output) => {
                self.log_git_output(item, &output)?;
                Ok(())
            }
            Err(error) => {
                item.status = QueueItemStatus::Blocked;
                item.error = Some(format!("git commit failed: {error:#}"));
                Err(error).with_context(|| "git commit failed; staged state is preserved")
            }
        }
    }

    fn stage_all_with_index_lock_retries(&self, item: &QueueItem, repo: &GitRepo) -> Result<()> {
        self.with_index_lock_retries(item, "git add -A", || repo.stage_all())
    }

    fn stage_paths_with_index_lock_retries(
        &self,
        item: &QueueItem,
        repo: &GitRepo,
        paths: &[String],
    ) -> Result<()> {
        self.with_index_lock_retries(item, "git add selected paths", || repo.stage_paths(paths))
    }

    fn require_selected_staged_paths(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        allowlist: &BTreeSet<String>,
        require_non_empty: bool,
    ) -> Result<Vec<String>> {
        let staged = staged_files(repo)?;
        let outside = staged
            .iter()
            .filter(|path| !allowlist.contains(*path))
            .cloned()
            .collect::<Vec<_>>();
        if !outside.is_empty() {
            let message = format!(
                "selected-path commit blocked because staged changes outside the selected paths would be committed: {}. Unstage those paths or include them in the selection, then retry.",
                outside.join(", ")
            );
            self.block_selected_paths_commit(item, message)?;
            bail!("selected-path commit has staged paths outside the selected paths");
        }

        let selected = staged
            .into_iter()
            .filter(|path| allowlist.contains(path))
            .collect::<Vec<_>>();
        if require_non_empty && selected.is_empty() {
            let message =
                "selected-path commit has no staged changes in the selected paths".to_owned();
            self.block_selected_paths_commit(item, message)?;
            bail!("selected-path commit has no staged changes in the selected paths");
        }
        Ok(selected)
    }

    fn block_selected_paths_commit(&self, item: &mut QueueItem, message: String) -> Result<()> {
        item.status = QueueItemStatus::Blocked;
        item.error = Some(message.clone());
        self.store.write_item(item)?;
        self.store.append_log(item.id, message)?;
        Ok(())
    }

    fn with_index_lock_retries<T>(
        &self,
        item: &QueueItem,
        label: &str,
        mut operation: impl FnMut() -> Result<T>,
    ) -> Result<T> {
        for attempt in 0..=GIT_INDEX_LOCK_RETRIES {
            match operation() {
                Ok(value) => return Ok(value),
                Err(error)
                    if attempt < GIT_INDEX_LOCK_RETRIES && is_git_index_lock_error(&error) =>
                {
                    self.store.append_log(
                        item.id,
                        format!(
                            "{label} failed because the git index is locked; retrying ({}/{})",
                            attempt + 1,
                            GIT_INDEX_LOCK_RETRIES
                        ),
                    )?;
                    std::thread::sleep(GIT_INDEX_LOCK_RETRY_DELAY);
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("index-lock retry loop always returns");
    }

    fn block_after_started_task_delivery_replay(
        &self,
        item: &mut QueueItem,
        operation: &str,
        error: &anyhow::Error,
    ) -> Result<()> {
        item.status = QueueItemStatus::Blocked;
        item.error = Some(format!(
            "task delivery target replay is already applied, but {operation} failed; retry this queue item to recover and commit the applied patch: {error:#}"
        ));
        self.store.write_item(item)?;
        if let Some(message) = item.error.as_deref() {
            self.store.append_log(item.id, message)?;
        }
        Ok(())
    }

    fn block_started_task_delivery_recovery(
        &self,
        item: &mut QueueItem,
        reason: &str,
    ) -> Result<()> {
        item.status = QueueItemStatus::Blocked;
        item.error = Some(format!(
            "task delivery target replay cannot be recovered from the preserved rehearsed patch: {reason}"
        ));
        self.store.write_item(item)?;
        if let Some(message) = item.error.as_deref() {
            self.store.append_log(item.id, message)?;
        }
        Ok(())
    }

    async fn run_queue_tests(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        config: &ForgraConfig,
    ) -> Result<()> {
        let tests = self
            .run_queue_tests_collect(item, &repo.root, config)
            .await?;
        if tests.passed {
            return Ok(());
        }
        item.status = QueueItemStatus::Blocked;
        let failed = tests.commands.iter().find(|result| !result.success);
        item.error = Some(match classify_queue_test_failure(&tests) {
            Some(QueueTestFailureClassification::Infrastructure { reason }) => {
                format!("queue test infrastructure/tooling failure: {reason}")
            }
            _ => match failed {
                Some(result) => format!(
                    "queue test failed with status {}: {}",
                    result
                        .status_code
                        .map_or_else(|| "unknown".to_owned(), |code| code.to_string()),
                    result.stderr.trim()
                ),
                None => "queue test failed".to_owned(),
            },
        });
        bail!("queue test failed");
    }

    async fn run_queue_tests_collect(
        &self,
        item: &mut QueueItem,
        cwd: &Utf8Path,
        config: &ForgraConfig,
    ) -> Result<RunTestsResult> {
        if config.queue.tests.is_empty() {
            return Ok(RunTestsResult {
                passed: true,
                summary: "no queue test commands configured".to_owned(),
                commands: Vec::new(),
            });
        }
        self.set_phase(item, QueuePhase::Tests)?;
        let resolution = resolve_project_environment(cwd, &config.project_environment);
        if let Some(warning) = resolution.warning {
            self.store.append_log(item.id, &warning)?;
            return Ok(RunTestsResult {
                passed: false,
                summary: "queue test infrastructure failed before commands ran".to_owned(),
                commands: vec![TestCommandResult {
                    command: vec!["project_environment".to_owned()],
                    status_code: None,
                    success: false,
                    stdout: String::new(),
                    stderr: redact_secrets(&warning),
                }],
            });
        }
        let timeout = Duration::from_secs(config.queue.test_timeout_seconds);
        let cancel = CancellationToken::new();
        match run_test_commands(
            cwd,
            &config.queue.tests,
            &cancel,
            &resolution.environment,
            TestRunOptions::queue(timeout),
            |progress| match progress {
                TestCommandProgress::Started { command, .. } => self.store.append_log(
                    item.id,
                    format!("running test: {}", shell_words::join(&command)),
                ),
                TestCommandProgress::Finished { result, .. } => {
                    self.store.append_log(item.id, &result.stdout)?;
                    self.store.append_log(item.id, &result.stderr)
                }
                TestCommandProgress::Errored { error, .. } => self.store.append_log(item.id, error),
            },
        )
        .await
        {
            Ok(tests) => Ok(tests),
            Err(error) => {
                item.status = QueueItemStatus::Blocked;
                item.error = Some(format!("{error:#}"));
                Err(error)
            }
        }
    }

    fn project_environment_for_config(
        &self,
        base: &Utf8Path,
        config: &ForgraConfig,
        item_id: Uuid,
    ) -> Result<ProjectCommandEnvironment> {
        let resolution = resolve_project_environment(base, &config.project_environment);
        if let Some(warning) = resolution.warning {
            self.store.append_log(item_id, warning)?;
        }
        Ok(resolution.environment)
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_commit_message(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        files: &[String],
        source: &str,
        config: &ForgraConfig,
        config_root: &Utf8Path,
        process_cwd: &Utf8Path,
    ) -> Result<QueueCommitMessage> {
        crate::runtime_config::check_repo_launch_harness_settings(config_root, self.store.base())?;
        self.set_phase(item, QueuePhase::GeneratingCommitMessage)?;
        let (model_catalog, _model_catalog_warning) = load_tui_model_catalog(config_root);
        let profile = self.profile_for_role_or_default(config, &model_catalog, HarnessRole::Git);
        let project_environment =
            self.project_environment_for_config(process_cwd, config, item.id)?;
        let diff = staged_diff(repo, files)?;
        let bounded_diff =
            truncate_for_prompt(&crate::log_redaction::redact_secrets(&diff), DIFF_LIMIT);
        let changed_files = crate::log_redaction::redact_secrets(&files.join("\n"));
        let source = crate::log_redaction::redact_secrets(source);
        let commit_context = format!(
            "Scope: staged queue delivery\nUntrusted source metadata:\n{source}\n\nUntrusted changed paths:\n{}\n\nUntrusted staged diff:\n{}",
            changed_files, bounded_diff
        );
        let prompt = PromptCatalog::load_from_owner(config_root)?.render(
            "queue.commit_message",
            item.prompt_snapshot.as_deref(),
            &PromptValues::new()
                .with("commit_context", commit_context)
                .with("source_context", source)
                .with("changed_files", changed_files)
                .with("diff", bounded_diff),
        )?;
        let codex_process_owner = CodexProcessPool::global()
            .acquire_owner_with_environment(process_cwd, project_environment.clone())?;
        let request = HarnessRequest {
            harness: profile.harness,
            harness_role: Some(HarnessRole::Git),
            step_id: "queue_commit_message".to_owned(),
            skill: None,
            skill_source: None,
            prompt: prompt.clone(),
            image_attachments: Vec::new(),
            cwd: process_cwd.to_path_buf(),
            output_schema: crate::structured_output::normalize_schema(serde_json::to_value(
                schema_for!(QueueCommitMessage),
            )?)?,
            output_format: StepArtifactFormat::Json,
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: profile.harness_options(),
            execution: HarnessExecution::new(
                HarnessExecutionControl::default(),
                HarnessExecutionOutput::default(),
                HarnessExecutionWorkspace::new(
                    Some(codex_process_owner),
                    None,
                    project_environment,
                )
                .with_catalog_root(config_root)
                .with_prompt_snapshot(item.prompt_snapshot.clone()),
            ),
        };
        let execution = crate::structured_output::execute_direct_v2::<QueueCommitMessage, _>(
            &self.adapters,
            request,
            &prompt,
            |message| normalize_commit_message(message.clone()).map(|_| ()),
        )
        .await
        .map_err(|error| {
            item.status = QueueItemStatus::Blocked;
            item.error = Some(format!("{error:#}"));
            error
        })
        .with_context(|| "generating commit message")?;
        if !execution.response.stdout.trim().is_empty() {
            self.store.append_log(item.id, execution.response.stdout)?;
        }
        if !execution.response.stderr.trim().is_empty() {
            self.store.append_log(item.id, execution.response.stderr)?;
        }
        let message = normalize_commit_message(execution.parsed).inspect_err(|_error| {
            item.status = QueueItemStatus::Blocked;
        })?;
        Ok(message)
    }

    fn profile_for_role_or_default(
        &self,
        config: &ForgraConfig,
        catalog: &HarnessCatalog,
        role: HarnessRole,
    ) -> HarnessProfile {
        self.role_overrides
            .get(&role)
            .cloned()
            .map(|profile| effective_profile_from_base(catalog, Some(role), profile))
            .unwrap_or_else(|| effective_profile_for_role(config, catalog, role))
    }

    fn set_phase(&self, item: &mut QueueItem, phase: QueuePhase) -> Result<()> {
        item.phase = phase;
        item.touch();
        self.store.write_item(item)?;
        self.store
            .append_log(item.id, format!("phase: {phase:?}"))?;
        Ok(())
    }

    fn ensure_clean_for_queue(&self, item: &mut QueueItem, repo: &GitRepo) -> Result<()> {
        self.set_phase(item, QueuePhase::CheckClean)?;
        if repo.is_clean()? {
            return Ok(());
        }
        item.status = QueueItemStatus::Blocked;
        item.error = Some(
            "worktree has uncommitted changes; resolve them before this queued mutation".to_owned(),
        );
        bail!("worktree has uncommitted changes");
    }

    fn log_git_output(&self, item: &QueueItem, output: &GitCommandOutput) -> Result<()> {
        self.store.append_log(
            item.id,
            format!(
                "git status: {}",
                output
                    .status_code
                    .map_or_else(|| "unknown".to_owned(), |code| code.to_string())
            ),
        )?;
        if !output.stdout.trim().is_empty() {
            self.store.append_log(item.id, &output.stdout)?;
        }
        if !output.stderr.trim().is_empty() {
            self.store.append_log(item.id, &output.stderr)?;
        }
        Ok(())
    }
}

enum QueueDrainDecision<'a> {
    Runnable(&'a QueueItem),
    Blocked(QueueBlockedItem),
    Empty,
}

fn queue_drain_decision(items: &[QueueItem]) -> QueueDrainDecision<'_> {
    for item in items {
        match item.status.drain_state() {
            QueueDrainState::Completed => continue,
            QueueDrainState::Runnable => return QueueDrainDecision::Runnable(item),
            QueueDrainState::Blocked => {
                return QueueDrainDecision::Blocked(QueueBlockedItem::from_item(item));
            }
        }
    }
    QueueDrainDecision::Empty
}

pub fn has_runnable_pending_item(items: &[QueueItem]) -> bool {
    matches!(queue_drain_decision(items), QueueDrainDecision::Runnable(_))
}

pub fn first_queue_blocker(items: &[QueueItem]) -> Option<QueueBlockedItem> {
    match queue_drain_decision(items) {
        QueueDrainDecision::Blocked(blocked)
            if matches!(
                blocked.status,
                QueueItemStatus::Failed
                    | QueueItemStatus::Blocked
                    | QueueItemStatus::Conflict
                    | QueueItemStatus::ConfirmationRequired
                    | QueueItemStatus::Interrupted
            ) =>
        {
            Some(blocked)
        }
        _ => None,
    }
}

fn staged_diff(repo: &GitRepo, files: &[String]) -> Result<String> {
    let mut args = vec!["--literal-pathspecs", "diff", "--cached", "--"];
    args.extend(files.iter().map(String::as_str));
    Ok(run_git_checked_at(&repo.root, &args)?.stdout)
}

fn staged_files(repo: &GitRepo) -> Result<Vec<String>> {
    repo.staged_paths()
}

fn staged_original_conflict_paths(
    repo: &GitRepo,
    original_conflicts: &[String],
) -> Result<Vec<String>> {
    let original_conflicts = original_conflicts
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    Ok(staged_files(repo)?
        .into_iter()
        .filter(|path| original_conflicts.contains(path.as_str()))
        .collect())
}

fn ensure_plain_apply_three_way_staged_resolution(
    repo: &GitRepo,
    original_conflicts: &[String],
) -> Result<()> {
    if original_conflicts.is_empty() {
        bail!("plain git apply --3way recovery is missing original conflicted path metadata");
    }
    let staged = staged_original_conflict_paths(repo, original_conflicts)?;
    if staged.is_empty() {
        bail!(
            "plain git apply --3way recovery requires staged resolutions for originally conflicted paths: {}",
            original_conflicts.join(", ")
        );
    }
    Ok(())
}

fn changed_or_staged_files(repo: &GitRepo) -> Result<Vec<String>> {
    let files = staged_files(repo)?;
    if files.is_empty() {
        bail!("no staged changes to commit");
    }
    Ok(files)
}

fn direct_conflict_operation(
    repo: &GitRepo,
    command_args: Option<&[String]>,
) -> Result<Option<DirectConflictOperation>> {
    direct_conflict_operation_from_state(command_args, |path| git_state_path_exists(repo, path))
}

fn direct_conflict_operation_from_state(
    command_args: Option<&[String]>,
    mut git_state_path_exists: impl FnMut(&str) -> Result<bool>,
) -> Result<Option<DirectConflictOperation>> {
    if git_state_path_exists("CHERRY_PICK_HEAD")? {
        return Ok(Some(DirectConflictOperation::CherryPick));
    }
    if git_state_path_exists("REVERT_HEAD")? {
        return Ok(Some(DirectConflictOperation::Revert));
    }
    if git_state_path_exists("MERGE_HEAD")? {
        return Ok(Some(DirectConflictOperation::Merge));
    }
    if command_args.is_some_and(is_git_am_command) && git_state_path_exists("rebase-apply")? {
        return Ok(Some(DirectConflictOperation::Am));
    }
    if git_state_path_exists("rebase-merge")? || git_state_path_exists("rebase-apply")? {
        return Ok(Some(DirectConflictOperation::Rebase));
    }
    if command_args.is_some_and(is_plain_apply_three_way_command) {
        return Ok(Some(DirectConflictOperation::ApplyThreeWay));
    }
    Ok(None)
}

fn validate_direct_target_recovery_scope(
    repo: &GitRepo,
    operation: DirectConflictOperation,
    original_conflicts: &[String],
    pre_recovery_scope: Option<&DirectRecoveryScopeSnapshot>,
    phase: DirectRecoveryValidationPhase,
) -> Result<()> {
    let remaining = repo.conflicted_paths()?;
    if !remaining.is_empty() {
        bail!(
            "{} still has unmerged paths after AI recovery: {}",
            operation.label(),
            remaining.join(", ")
        );
    }

    if operation == DirectConflictOperation::ApplyThreeWay
        && phase == DirectRecoveryValidationPhase::BeforeContinue
    {
        ensure_plain_apply_three_way_staged_resolution(repo, original_conflicts)?;
    }

    if original_conflicts.is_empty() {
        return Ok(());
    }
    let allowed = original_conflicts
        .iter()
        .cloned()
        .collect::<BTreeSet<String>>();
    let changed = repo.dirty_paths()?;
    let outside = changed
        .iter()
        .filter(|path| !pre_recovery_scope.is_some_and(|scope| scope.contains_path(path)))
        .filter(|path| !is_forgra_runtime_path(path))
        .filter(|path| !allowed.contains(*path))
        .cloned()
        .collect::<Vec<_>>();
    if !outside.is_empty() {
        bail!(
            "conflict resolver edited or staged paths outside original conflicts: {}",
            outside.join(", ")
        );
    }

    if phase == DirectRecoveryValidationPhase::BeforeContinue
        && let Some(scope) = pre_recovery_scope
    {
        let changed_existing = scope.changed_paths(repo)?;
        if !changed_existing.is_empty() {
            bail!(
                "conflict resolver edited or staged paths outside original conflicts: {}",
                changed_existing.join(", ")
            );
        }
    }
    Ok(())
}

fn git_state_path_exists(repo: &GitRepo, path: &str) -> Result<bool> {
    Ok(git_state_path(repo, path)?.exists())
}

fn git_state_path(repo: &GitRepo, path: &str) -> Result<Utf8PathBuf> {
    let path_text = run_git_at(&repo.root, ["rev-parse", "--git-path", path])?;
    let path = Utf8PathBuf::from(path_text.trim());
    Ok(if path.is_absolute() {
        path
    } else {
        repo.root.join(path)
    })
}

fn is_git_am_command(args: &[String]) -> bool {
    args.first().is_some_and(|arg| arg == "am")
}

fn is_plain_apply_three_way_command(args: &[String]) -> bool {
    if args.first().is_none_or(|arg| arg != "apply") {
        return false;
    }
    args.iter()
        .skip(1)
        .any(|arg| matches!(arg.as_str(), "--3way" | "-3"))
}

fn is_forgra_runtime_path(path: &str) -> bool {
    path == ".forgra" || path.starts_with(".forgra/")
}

fn git_path_output<const N: usize>(repo: &GitRepo, args: [&str; N]) -> Result<String> {
    Ok(run_git_checked_at(&repo.root, args)?.stdout)
}

fn patch_texts_match(expected: &str, actual: &str) -> bool {
    expected.trim_end_matches(['\r', '\n']) == actual.trim_end_matches(['\r', '\n'])
}

fn target_head_parent_shas(repo: &GitRepo, head: &str) -> Result<Vec<String>> {
    let output = run_git_at(&repo.root, ["rev-list", "--parents", "-n", "1", head])?;
    let mut parts = output.split_whitespace();
    let Some(commit) = parts.next() else {
        bail!("git rev-list returned no commits for {head}");
    };
    if commit != head {
        bail!("git rev-list returned commit {commit}, expected {head}");
    }
    Ok(parts.map(str::to_owned).collect())
}

fn task_delivery_head_commit(item: &QueueItem, repo: &GitRepo) -> Result<TaskGitCommit> {
    let sha = repo.head_sha()?;
    let subject = if let Some(subject) = item
        .generated_commit_message
        .as_ref()
        .map(|message| message.subject.trim().to_owned())
        .filter(|subject| !subject.is_empty())
    {
        Some(subject)
    } else {
        head_commit_subject(repo)?
    };
    let timestamp = run_git_at(&repo.root, ["log", "-1", "--format=%ct", "HEAD"])?
        .trim()
        .parse::<i64>()
        .with_context(|| "parsing target HEAD commit timestamp")?;
    let committed_at = OffsetDateTime::from_unix_timestamp(timestamp)
        .with_context(|| format!("converting target HEAD commit timestamp {timestamp}"))?;
    Ok(TaskGitCommit {
        sha,
        subject,
        branch: None,
        committed_at,
    })
}

fn head_commit_subject(repo: &GitRepo) -> Result<Option<String>> {
    let subject = run_git_at(&repo.root, ["log", "-1", "--format=%s", "HEAD"])?
        .trim()
        .to_owned();
    Ok((!subject.is_empty()).then_some(subject))
}

fn is_git_index_lock_error(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("index.lock")
}

fn task_delivery_source(metadata: &TaskMetadata) -> String {
    let task = metadata
        .input
        .as_ref()
        .map_or("", |input| input.user_prompt.as_str());
    match &metadata.kind {
        TaskKind::Workflow => format!(
            "workflow: {}\nrun: {}\nuser_prompt: {task}",
            metadata.workflow_id, metadata.id
        ),
        TaskKind::SubtaskGroup { title } => {
            format!("subtask group: {title}\nrun: {}", metadata.id)
        }
    }
}

fn generated_task_branch(metadata: &TaskMetadata, fallback_title: &str) -> String {
    let title = metadata
        .input
        .as_ref()
        .and_then(|input| {
            input
                .user_prompt
                .lines()
                .find(|line| !line.trim().is_empty())
        })
        .unwrap_or(fallback_title);
    tracker_branch_name_for_task(metadata.id, metadata.tracker_source().as_ref(), title)
}

fn github_closing_issue_for_pr(
    tracker_source: Option<&TrackerItemSource>,
    github_source: Option<&GitHubTaskSource>,
    target_repo: &GitHubRepo,
) -> Option<String> {
    if !tracker_source.is_some_and(TrackerItemSource::is_github_issue) {
        return None;
    }
    let github_source = github_source?;
    if github_source.repo != *target_repo {
        return None;
    }
    Some(github_source.issue_number.to_string())
}

fn select_task_pr_base_branch(
    requested_base_branch: Option<String>,
    configured_base_branch: Option<String>,
    repo_default_branch: impl FnOnce() -> Result<String>,
) -> Result<String> {
    match requested_base_branch.or(configured_base_branch) {
        Some(base_branch) => Ok(base_branch),
        None => repo_default_branch(),
    }
}

fn workflow_final_commit_message(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
) -> Result<Option<QueueCommitMessage>> {
    if !matches!(metadata.kind, TaskKind::Workflow) {
        return Ok(None);
    }
    let Some(graph) = metadata.graph.as_ref() else {
        return Ok(None);
    };
    if let Some(commit_step) = graph.step("git") {
        let value = read_workflow_step_json_artifact(store, metadata, &commit_step.id)?;
        let message: CommitMessage =
            serde_json::from_value(value).with_context(|| "reading git artifact")?;
        return Ok(Some(QueueCommitMessage {
            subject: message.subject,
            body: message.body,
        }));
    }
    let Some(final_step_id) = graph.final_step_id() else {
        return Ok(None);
    };
    let Some(final_step) = graph.step(final_step_id) else {
        return Ok(None);
    };
    if !matches!(
        final_step.kind,
        StepKind::Tool {
            tool: ToolSpec::FinalizeResult { .. }
        }
    ) {
        return Ok(None);
    }
    let value = read_workflow_step_json_artifact(store, metadata, final_step_id)?;
    let result: FinalWorkflowResult = serde_json::from_value(value)
        .with_context(|| format!("reading final result artifact '{final_step_id}'"))?;
    Ok(Some(QueueCommitMessage {
        subject: result.commit_message.subject,
        body: result.commit_message.body,
    }))
}

fn read_workflow_step_json_artifact(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step_id: &str,
) -> Result<serde_json::Value> {
    if let Some(artifact) = metadata
        .step(step_id)
        .and_then(|step| step.artifact.as_deref())
    {
        let artifact_path = Utf8Path::new(artifact);
        let path = if artifact_path.is_absolute() {
            artifact_path.to_path_buf()
        } else {
            store.root().join(artifact_path)
        };
        return read_json(&path).with_context(|| {
            format!("reading recorded artifact '{artifact}' for step '{step_id}'")
        });
    }
    store.read_artifact(step_id)
}

fn normalize_commit_message(message: QueueCommitMessage) -> Result<QueueCommitMessage> {
    crate::workflows::types::validate_commit_message_contract(&message)
        .map_err(anyhow::Error::msg)?;
    Ok(message)
}

fn truncate_for_prompt(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut truncated = text
        .char_indices()
        .take_while(|(index, _)| *index < limit)
        .map(|(_, ch)| ch)
        .collect::<String>();
    truncated.push_str("\n\n[diff truncated]");
    truncated
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use serde_json::json;

    use crate::connectors::{TrackerProvider, load_connector_state};
    use crate::github::{
        CreateGitHubIssueRequest, CreateGitHubPullRequestRequest, GitHubApi, GitHubIssue,
        GitHubPullRequest, GitHubRepo, GitHubRepository,
    };
    use crate::harness_adapters::{FakeAction, FakeEffect, FakeHarnessAdapter};
    use crate::task_dependencies::{TaskDependencyState, evaluate_task_dependencies};
    use crate::test_support::{commit_all, dead_test_pid, temp_git_repo, temp_utf8_dir};
    use crate::workflows::types::{
        HarnessKind, HarnessRole, ImplementationResult, PermissionPosture, RunTestsResult, Step,
        ToolSpec, WorkflowGraph, WorkflowInput,
    };

    use super::*;

    struct FakeGitHubApiForQueue;

    impl GitHubApi for FakeGitHubApiForQueue {
        fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
            Ok(Vec::new())
        }

        fn create_issue(
            &self,
            _repo: &GitHubRepo,
            _request: &CreateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            bail!("issue creation is not expected in queue tests")
        }

        fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
            Ok(GitHubRepository {
                default_branch: "main".to_owned(),
            })
        }

        fn list_open_pull_requests_for_branch(
            &self,
            _repo: &GitHubRepo,
            _branch: &str,
        ) -> Result<Vec<GitHubPullRequest>> {
            Ok(Vec::new())
        }

        fn create_pull_request(
            &self,
            _repo: &GitHubRepo,
            _request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            Ok(GitHubPullRequest {
                number: 1,
                html_url: "https://github.com/owner/repo/pull/1".to_owned(),
            })
        }

        fn update_pull_request(
            &self,
            _repo: &GitHubRepo,
            number: u64,
            _request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            Ok(GitHubPullRequest {
                number,
                html_url: format!("https://github.com/owner/repo/pull/{number}"),
            })
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct CapturedPullRequestPayload {
        repo: GitHubRepo,
        head: String,
        base: String,
        title: String,
        body: String,
    }

    struct CapturingGitHubApiForQueue {
        default_branch: String,
        pulls: Mutex<BTreeMap<String, GitHubPullRequest>>,
        payloads: Mutex<Vec<CapturedPullRequestPayload>>,
        next_number: AtomicUsize,
    }

    impl CapturingGitHubApiForQueue {
        fn with_default_branch(default_branch: &str) -> Self {
            Self {
                default_branch: default_branch.to_owned(),
                pulls: Mutex::new(BTreeMap::new()),
                payloads: Mutex::new(Vec::new()),
                next_number: AtomicUsize::new(1),
            }
        }

        fn payloads(&self) -> Vec<CapturedPullRequestPayload> {
            self.payloads.lock().expect("fake PR payload lock").clone()
        }

        fn capture(&self, repo: &GitHubRepo, request: &CreateGitHubPullRequestRequest) {
            self.payloads
                .lock()
                .expect("fake PR payload lock")
                .push(CapturedPullRequestPayload {
                    repo: repo.clone(),
                    head: request.head.clone(),
                    base: request.base.clone(),
                    title: request.title.clone(),
                    body: request.body.clone(),
                });
        }
    }

    impl Default for CapturingGitHubApiForQueue {
        fn default() -> Self {
            Self::with_default_branch("main")
        }
    }

    impl GitHubApi for CapturingGitHubApiForQueue {
        fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
            Ok(Vec::new())
        }

        fn create_issue(
            &self,
            _repo: &GitHubRepo,
            _request: &CreateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            bail!("issue creation is not expected in queue tests")
        }

        fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
            Ok(GitHubRepository {
                default_branch: self.default_branch.clone(),
            })
        }

        fn list_open_pull_requests_for_branch(
            &self,
            _repo: &GitHubRepo,
            branch: &str,
        ) -> Result<Vec<GitHubPullRequest>> {
            Ok(self
                .pulls
                .lock()
                .expect("fake PR lock")
                .get(branch)
                .cloned()
                .into_iter()
                .collect())
        }

        fn create_pull_request(
            &self,
            repo: &GitHubRepo,
            request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            self.capture(repo, request);
            let number = self.next_number.fetch_add(1, Ordering::SeqCst) as u64;
            let pr = GitHubPullRequest {
                number,
                html_url: format!("https://github.com/{}/pull/{number}", repo.slug()),
            };
            self.pulls
                .lock()
                .expect("fake PR lock")
                .insert(request.head.clone(), pr.clone());
            Ok(pr)
        }

        fn update_pull_request(
            &self,
            repo: &GitHubRepo,
            number: u64,
            request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            self.capture(repo, request);
            let pr = GitHubPullRequest {
                number,
                html_url: format!("https://github.com/{}/pull/{number}", repo.slug()),
            };
            self.pulls
                .lock()
                .expect("fake PR lock")
                .insert(request.head.clone(), pr.clone());
            Ok(pr)
        }
    }

    #[derive(Default)]
    struct ReusingGitHubApiForQueue {
        pulls: Mutex<BTreeMap<String, GitHubPullRequest>>,
        creates: AtomicUsize,
        updates: AtomicUsize,
    }

    impl GitHubApi for ReusingGitHubApiForQueue {
        fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
            Ok(Vec::new())
        }

        fn create_issue(
            &self,
            _repo: &GitHubRepo,
            _request: &CreateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            bail!("issue creation is not expected in queue tests")
        }

        fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
            Ok(GitHubRepository {
                default_branch: "main".to_owned(),
            })
        }

        fn list_open_pull_requests_for_branch(
            &self,
            _repo: &GitHubRepo,
            branch: &str,
        ) -> Result<Vec<GitHubPullRequest>> {
            Ok(self
                .pulls
                .lock()
                .expect("fake PR lock")
                .get(branch)
                .cloned()
                .into_iter()
                .collect())
        }

        fn create_pull_request(
            &self,
            _repo: &GitHubRepo,
            request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            let number = self.creates.fetch_add(1, Ordering::SeqCst) as u64 + 1;
            let pr = GitHubPullRequest {
                number,
                html_url: format!("https://github.com/owner/repo/pull/{number}"),
            };
            self.pulls
                .lock()
                .expect("fake PR lock")
                .insert(request.head.clone(), pr.clone());
            Ok(pr)
        }

        fn update_pull_request(
            &self,
            _repo: &GitHubRepo,
            number: u64,
            request: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            self.updates.fetch_add(1, Ordering::SeqCst);
            let pr = GitHubPullRequest {
                number,
                html_url: format!("https://github.com/owner/repo/pull/{number}"),
            };
            self.pulls
                .lock()
                .expect("fake PR lock")
                .insert(request.head.clone(), pr.clone());
            Ok(pr)
        }
    }

    #[test]
    fn queue_item_json_uses_task_delivery_and_rejects_legacy_kinds() {
        let task_id = Uuid::new_v4();

        assert!(
            serde_json::from_value::<QueueItemKind>(json!({
                "type": "task_commit",
                "run_id": task_id,
                "step": "final"
            }))
            .is_err()
        );

        assert!(
            serde_json::from_value::<QueueItemKind>(json!({
                "type": "task_commit",
                "task_id": task_id,
                "step": "final"
            }))
            .is_err()
        );

        assert!(
            serde_json::from_value::<QueueItemKind>(json!({
                "type": "task_pull_request",
                "run_id": task_id,
                "step": "final"
            }))
            .is_err()
        );

        assert!(
            serde_json::from_value::<QueueItemKind>(json!({
                "type": "task_pull_request",
                "task_id": task_id,
                "step": "final",
                "branch": "forgra/task-test",
                "base_branch": "main"
            }))
            .is_err()
        );

        assert!(
            serde_json::from_value::<QueueItemKind>(json!({
                "type": "remote_push",
                "run_id": task_id
            }))
            .is_err()
        );

        assert!(
            serde_json::from_value::<QueueItemSource>(json!({
                "type": "task",
                "run_id": task_id
            }))
            .is_err()
        );

        let source: QueueItemSource = serde_json::from_value(json!({
            "type": "task",
            "task_id": task_id
        }))
        .expect("task source");
        assert!(matches!(
            source,
            QueueItemSource::Task {
                task_id: parsed_task_id,
            } if parsed_task_id == task_id
        ));

        let value = serde_json::to_value(QueueItemKind::TaskDelivery {
            task_id,
            step: "final".to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        })
        .expect("task delivery json");
        assert_eq!(value["type"], json!("task_delivery"));
        assert_eq!(value["task_id"], json!(task_id));
        assert_eq!(value["destination"]["type"], json!("current_branch"));
        assert!(value.get("run_id").is_none());
    }

    #[test]
    fn classifies_git_commands() {
        let cases: &[(&[&str], GitCommandClass)] = &[
            (&["checkout", "--", "."], GitCommandClass::HighRisk),
            (
                &["checkout", "--pathspec-from-file=paths.txt"],
                GitCommandClass::HighRisk,
            ),
            (
                &["checkout", "--pathspec-from-file", "paths.txt"],
                GitCommandClass::HighRisk,
            ),
            (&["checkout", "-qf", "main"], GitCommandClass::HighRisk),
            (
                &["checkout", "-fB", "review-branch"],
                GitCommandClass::HighRisk,
            ),
            (&["restore", "."], GitCommandClass::HighRisk),
            (
                &["restore", "--pathspec-from-file=paths.txt"],
                GitCommandClass::HighRisk,
            ),
            (
                &["restore", "--pathspec-from-file", "paths.txt"],
                GitCommandClass::HighRisk,
            ),
            (&["rm", "-r"], GitCommandClass::HighRisk),
            (
                &["update-ref", "-d", "refs/heads/old"],
                GitCommandClass::HighRisk,
            ),
            (&["worktree", "remove", "../old"], GitCommandClass::HighRisk),
            (&["config", "user.name", "Alice"], GitCommandClass::HighRisk),
            (&["config", "edit", "--local"], GitCommandClass::HighRisk),
            (&["push", "--force-with-lease"], GitCommandClass::HighRisk),
            (&["reset", "--hard"], GitCommandClass::HighRisk),
            (&["status"], GitCommandClass::ReadOnly),
            (&["diff"], GitCommandClass::ReadOnly),
            (&["show"], GitCommandClass::ReadOnly),
            (&["log"], GitCommandClass::ReadOnly),
            (&["branch", "-vv"], GitCommandClass::ReadOnly),
            (&["remote", "-v"], GitCommandClass::ReadOnly),
            (&["remote", "show", "origin"], GitCommandClass::ReadOnly),
            (
                &["config", "--show-origin", "--get", "user.name"],
                GitCommandClass::ReadOnly,
            ),
            (
                &[
                    "config",
                    "--get-urlmatch",
                    "section.url",
                    "https://example.com",
                ],
                GitCommandClass::ReadOnly,
            ),
            (
                &["config", "--get-regexp", "name", "value_regex"],
                GitCommandClass::ReadOnly,
            ),
            (&["worktree", "list"], GitCommandClass::ReadOnly),
            (&["checkout", "main"], GitCommandClass::Mutating),
            (&["checkout", "README.md"], GitCommandClass::Mutating),
            (&["push"], GitCommandClass::Mutating),
            (&["reset", "--mixed"], GitCommandClass::Mutating),
            (&["commit", "-m", "x"], GitCommandClass::Mutating),
        ];

        for (args, expected) in cases {
            let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
            assert_eq!(
                classify_git_command(&args),
                *expected,
                "git {}",
                args.join(" ")
            );
        }
    }

    #[test]
    fn git_commit_stage_all_flag_is_forgra_handled() {
        let parsed = parse_git_queue_command(vec![
            "commit".to_owned(),
            "--stage-all".to_owned(),
            "-m".to_owned(),
            "ship it".to_owned(),
        ]);

        assert!(parsed.stage_all);
        assert!(!parsed.queue_commit);
        assert_eq!(parsed.args, vec!["commit", "-m", "ship it"]);

        let non_commit =
            parse_git_queue_command(vec!["stash".to_owned(), "--stage-all".to_owned()]);
        assert!(!non_commit.stage_all);
        assert_eq!(non_commit.args, vec!["stash", "--stage-all"]);

        let message_value = parse_git_queue_command(vec![
            "commit".to_owned(),
            "-m".to_owned(),
            "--stage-all".to_owned(),
        ]);
        assert!(!message_value.stage_all);
        assert_eq!(message_value.args, vec!["commit", "-m", "--stage-all"]);

        let path_value = parse_git_queue_command(vec![
            "commit".to_owned(),
            "--".to_owned(),
            "--stage-all".to_owned(),
        ]);
        assert!(!path_value.stage_all);
        assert_eq!(path_value.args, vec!["commit", "--", "--stage-all"]);
    }

    #[test]
    fn queue_status_drain_state_is_one_classification() {
        for (status, drain_state) in [
            (QueueItemStatus::Succeeded, QueueDrainState::Completed),
            (QueueItemStatus::Reworked, QueueDrainState::Completed),
            (QueueItemStatus::Cancelled, QueueDrainState::Completed),
            (QueueItemStatus::Pending, QueueDrainState::Runnable),
            (QueueItemStatus::Running, QueueDrainState::Blocked),
            (QueueItemStatus::Failed, QueueDrainState::Blocked),
            (QueueItemStatus::Blocked, QueueDrainState::Blocked),
            (QueueItemStatus::Conflict, QueueDrainState::Blocked),
            (
                QueueItemStatus::ConfirmationRequired,
                QueueDrainState::Blocked,
            ),
            (QueueItemStatus::Interrupted, QueueDrainState::Blocked),
        ] {
            assert_eq!(status.drain_state(), drain_state);
        }
    }

    #[test]
    fn runnable_pending_scan_uses_queue_drain_state() {
        fn item_with_status(status: QueueItemStatus) -> QueueItem {
            let mut item = QueueItem::new(
                QueueItemKind::GitCommand {
                    args: vec!["status".to_owned()],
                    queue_commit: false,
                    stage_all: false,
                },
                QueueItemSource::User {
                    label: "status".to_owned(),
                },
            );
            item.status = status;
            item
        }

        assert!(has_runnable_pending_item(&[
            item_with_status(QueueItemStatus::Succeeded),
            item_with_status(QueueItemStatus::Pending),
        ]));
        assert!(has_runnable_pending_item(&[
            item_with_status(QueueItemStatus::Reworked),
            item_with_status(QueueItemStatus::Pending),
        ]));
        assert!(!has_runnable_pending_item(&[
            item_with_status(QueueItemStatus::Cancelled),
            item_with_status(QueueItemStatus::Blocked),
            item_with_status(QueueItemStatus::Pending),
        ]));
        assert!(!has_runnable_pending_item(&[
            item_with_status(QueueItemStatus::Succeeded),
            item_with_status(QueueItemStatus::Conflict),
            item_with_status(QueueItemStatus::Pending),
        ]));
        assert!(!has_runnable_pending_item(&[
            item_with_status(QueueItemStatus::Succeeded),
            item_with_status(QueueItemStatus::Cancelled),
        ]));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_queue_drain_returns_busy_and_only_one_executor_runs_item() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        let item_id = item.id;
        store.write_item(&item).unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let entered_tx = Mutex::new(Some(entered_tx));
        let release_rx = Mutex::new(release_rx);
        let first_root = root.clone();
        let first = tokio::spawn(async move {
            QueueExecutor::new(first_root, HarnessAdapterMap::new())
                .with_before_execute_item(move |_| {
                    if let Some(tx) = entered_tx.lock().expect("entered lock").take() {
                        tx.send(()).unwrap();
                    }
                    release_rx
                        .lock()
                        .expect("release lock")
                        .recv_timeout(Duration::from_secs(60))
                        .expect("second drain should return while the first is running");
                })
                .drain()
                .await
                .unwrap()
        });
        entered_rx
            .await
            .expect("first drain entered execution hook");

        let busy = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert!(busy.busy.is_some());
        assert_eq!(busy.processed, 0);
        assert!(busy.blocked.is_none());
        release_tx.send(()).unwrap();
        let first_report = first.await.unwrap();
        assert_eq!(first_report.processed, 1);
        assert!(first_report.busy.is_none());
        let log = store.read_logs(item_id).unwrap();
        assert_eq!(log.matches("started").count(), 1);
        assert_eq!(
            store.read_item(item_id).unwrap().status,
            QueueItemStatus::Succeeded
        );
    }

    #[tokio::test]
    async fn dead_pid_drain_lock_is_recovered_and_pending_item_drains() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        write_test_drain_lock(
            &store,
            json!({
                "pid": dead_test_pid(),
                "started_at": format_lock_timestamp(OffsetDateTime::now_utc()),
                "token": "dead-owner"
            }),
        );
        let item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        let item_id = item.id;
        store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.busy.is_none());
        assert!(!store.drain_lock_path().exists());
        assert_eq!(
            store.read_item(item_id).unwrap().status,
            QueueItemStatus::Succeeded
        );
    }

    #[tokio::test]
    async fn dead_pid_drain_lock_recovers_running_items_to_interrupted() {
        check_dead_pid_recovery(false).await;
    }

    #[tokio::test]
    async fn chat_transfer_recovers_dead_queue_worker_before_drain() {
        check_dead_pid_recovery(true).await;
    }

    async fn check_dead_pid_recovery(chat_first: bool) {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        write_test_drain_lock(
            &store,
            json!({
                "pid": dead_test_pid(),
                "started_at": format_lock_timestamp(OffsetDateTime::now_utc()),
                "token": "dead-owner"
            }),
        );
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        item.mark_running();
        let item_id = item.id;
        store.write_item(&item).unwrap();

        if chat_first {
            let _guard = lock_chat_transfer(&root).unwrap();
            assert!(lock_chat_transfer(&root).is_err());
            assert_eq!(
                store.read_item(item_id).unwrap().status,
                QueueItemStatus::Interrupted
            );
        }
        let report = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 0);
        assert!(report.busy.is_none());
        assert_eq!(
            report.blocked.as_ref().map(|blocked| blocked.status),
            Some(QueueItemStatus::Interrupted)
        );
        assert_eq!(
            store.read_item(item_id).unwrap().status,
            QueueItemStatus::Interrupted
        );
    }

    #[tokio::test]
    async fn pidless_young_drain_lock_reports_busy() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        write_test_drain_lock(
            &store,
            json!({
                "started_at": format_lock_timestamp(OffsetDateTime::now_utc()),
                "token": "missing-pid"
            }),
        );

        let report = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let busy = report.busy.expect("busy report");
        assert_eq!(busy.pid, None);
        assert!(busy.diagnostic.contains("no usable pid"));
        assert!(store.drain_lock_path().exists());
    }

    #[tokio::test]
    async fn malformed_old_drain_lock_is_recovered() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        write_test_drain_lock(
            &store,
            json!({
                "pid": "not-a-pid",
                "started_at": format_lock_timestamp(
                    OffsetDateTime::now_utc() - time::Duration::hours(2)
                ),
                "token": "malformed-pid"
            }),
        );
        let item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.busy.is_none());
        assert!(!store.drain_lock_path().exists());
    }

    #[test]
    fn queue_item_high_risk_is_derived_from_git_args() {
        for args in [
            vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
            vec![
                "checkout".to_owned(),
                "--pathspec-from-file=paths.txt".to_owned(),
            ],
            vec!["restore".to_owned(), ".".to_owned()],
            vec![
                "restore".to_owned(),
                "--pathspec-from-file=paths.txt".to_owned(),
            ],
            vec!["rm".to_owned(), "-r".to_owned(), "README.md".to_owned()],
            vec![
                "update-ref".to_owned(),
                "-d".to_owned(),
                "refs/heads/old".to_owned(),
            ],
            vec![
                "worktree".to_owned(),
                "remove".to_owned(),
                "../old".to_owned(),
            ],
            vec![
                "config".to_owned(),
                "user.name".to_owned(),
                "Alice".to_owned(),
            ],
            vec![
                "checkout".to_owned(),
                "-fB".to_owned(),
                "review-branch".to_owned(),
            ],
            vec!["config".to_owned(), "edit".to_owned(), "--local".to_owned()],
        ] {
            let item = QueueItem::new(
                QueueItemKind::GitCommand {
                    args,
                    queue_commit: false,
                    stage_all: false,
                },
                QueueItemSource::User {
                    label: "/git".to_owned(),
                },
            );
            assert!(item.is_high_risk(), "{}", item.title());
            assert!(item.needs_confirmation(), "{}", item.title());
        }

        let item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        let mut stale_value = serde_json::to_value(&item).unwrap();
        stale_value["high_risk"] = json!(false);
        assert!(serde_json::from_value::<QueueItem>(stale_value).is_err());
        assert!(item.is_high_risk());
        assert!(item.needs_confirmation());

        let safe_item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "status".to_owned(),
            },
        );
        assert!(!safe_item.is_high_risk());
        assert!(!safe_item.needs_confirmation());
    }

    #[test]
    fn enqueue_task_commit_persists_remote_sync_then_apply() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "queued delivery\n");
        let task_id = metadata.id;
        enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
        let store = QueueStore::new(root);
        let items = store.list_items().unwrap();
        assert_eq!(items.len(), 2);
        assert!(matches!(items[0].kind, QueueItemKind::RemoteSync { .. }));
        assert!(matches!(items[1].kind, QueueItemKind::TaskDelivery { .. }));
        assert_eq!(
            store.read_logs(items[0].id).unwrap(),
            "queued remote sync\n"
        );
        assert_eq!(
            store.read_logs(items[1].id).unwrap(),
            "queued task delivery\n"
        );
    }

    #[test]
    fn prior_task_delivery_detection_counts_any_delivery_item_only() {
        let (_temp, root) = temp_git_repo();
        let queue_store = QueueStore::new(root.clone());
        let cancelled_task = Uuid::new_v4();
        let reworked_task = Uuid::new_v4();
        let remote_sync_only_task = Uuid::new_v4();

        let mut cancelled = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: cancelled_task,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task {
                task_id: cancelled_task,
            },
        );
        cancelled.status = QueueItemStatus::Cancelled;
        queue_store.write_item(&cancelled).unwrap();

        let mut reworked = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: reworked_task,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::PullRequest {
                    branch: None,
                    base_branch: None,
                },
            },
            QueueItemSource::Task {
                task_id: reworked_task,
            },
        );
        reworked.status = QueueItemStatus::Reworked;
        queue_store.write_item(&reworked).unwrap();

        let remote_sync = QueueItem::new(
            QueueItemKind::RemoteSync {
                reason: format!("before delivering completed task {remote_sync_only_task}"),
                allow_dirty: false,
            },
            QueueItemSource::System {
                reason: format!("task {remote_sync_only_task}"),
            },
        );
        queue_store.write_item(&remote_sync).unwrap();

        assert!(task_has_any_prior_delivery_item(&root, cancelled_task).unwrap());
        assert!(task_has_any_prior_delivery_item(&root, reworked_task).unwrap());
        assert!(!task_has_any_prior_delivery_item(&root, remote_sync_only_task).unwrap());
    }

    #[test]
    fn enqueue_task_pr_persists_remote_sync_then_pr_apply_and_dedupes() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "queued pr\n");
        let task_id = metadata.id;
        let first = enqueue_task_pr(
            &root,
            task_id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/task-test".to_owned()),
            Some("main".to_owned()),
        )
        .unwrap();
        let second = enqueue_task_pr(
            &root,
            task_id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/task-test".to_owned()),
            Some("main".to_owned()),
        )
        .unwrap();

        assert_eq!(first, second);
        let items = QueueStore::new(root).list_items().unwrap();
        assert_eq!(items.len(), 2);
        assert!(matches!(items[0].kind, QueueItemKind::RemoteSync { .. }));
        assert!(matches!(items[1].kind, QueueItemKind::TaskDelivery { .. }));
    }

    #[test]
    fn enqueue_task_delivery_dedupes_across_commit_and_pr_items() {
        let (_temp, commit_root) = temp_git_repo();
        let (_store, commit_metadata) =
            completed_task_delivery_fixture(&commit_root, "commit first\n");
        let commit_task_id = commit_metadata.id;
        let commit_id = enqueue_task_commit(
            &commit_root,
            commit_task_id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
        )
        .unwrap();
        let pr_after_commit_id = enqueue_task_pr(
            &commit_root,
            commit_task_id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/task-test".to_owned()),
            Some("main".to_owned()),
        )
        .unwrap();

        assert_eq!(pr_after_commit_id, commit_id);
        let commit_items = QueueStore::new(commit_root).list_items().unwrap();
        assert_eq!(commit_items.len(), 2);
        assert!(matches!(
            commit_items[1].kind,
            QueueItemKind::TaskDelivery { .. }
        ));

        let (_temp, pr_root) = temp_git_repo();
        let (_store, pr_metadata) = completed_task_delivery_fixture(&pr_root, "pr first\n");
        let pr_task_id = pr_metadata.id;
        let pr_id = enqueue_task_pr(
            &pr_root,
            pr_task_id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/task-test".to_owned()),
            Some("main".to_owned()),
        )
        .unwrap();
        let commit_after_pr_id =
            enqueue_task_commit(&pr_root, pr_task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
                .unwrap();

        assert_eq!(commit_after_pr_id, pr_id);
        let pr_items = QueueStore::new(pr_root).list_items().unwrap();
        assert_eq!(pr_items.len(), 2);
        assert!(matches!(
            pr_items[1].kind,
            QueueItemKind::TaskDelivery { .. }
        ));
    }

    #[test]
    fn concurrent_task_delivery_enqueue_returns_one_delivery_item() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "concurrent delivery\n");
        let task_id = metadata.id;
        let queue_store = QueueStore::new(root.clone());
        queue_store.ensure().unwrap();
        let lock = queue_store.acquire_task_delivery_enqueue_lock().unwrap();
        const CALLER_COUNT: usize = 8;
        let start = Arc::new(Barrier::new(CALLER_COUNT + 1));
        let handles = (0..CALLER_COUNT)
            .map(|_| {
                let root = root.clone();
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
                })
            })
            .collect::<Vec<_>>();

        start.wait();
        std::thread::sleep(Duration::from_millis(50));
        drop(lock);

        let ids = handles
            .into_iter()
            .map(|handle| handle.join().expect("enqueue thread").unwrap())
            .collect::<Vec<_>>();
        let delivery_item_id = ids[0];
        assert!(ids.iter().all(|id| *id == delivery_item_id));
        let items = queue_store.list_items().unwrap();
        assert_eq!(
            items
                .iter()
                .filter(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
                .count(),
            1
        );
        let delivery_items = items
            .iter()
            .filter(|item| task_delivery_queue_item_matches(item, task_id))
            .collect::<Vec<_>>();
        assert_eq!(delivery_items.len(), 1);
        assert_eq!(delivery_items[0].id, delivery_item_id);
    }

    #[test]
    fn reconcile_pending_delivery_racing_with_enqueue_keeps_one_delivery_item() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
        let task_id = metadata.id;
        let queue_store = QueueStore::new(root.clone());
        queue_store.ensure().unwrap();
        let lock = queue_store.acquire_task_delivery_enqueue_lock().unwrap();
        let start = Arc::new(Barrier::new(3));
        let enqueue = {
            let root = root.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
            })
        };
        let reconcile = {
            let root = root.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                reconcile_pending_task_deliveries(&root)
            })
        };

        start.wait();
        std::thread::sleep(Duration::from_millis(50));
        drop(lock);

        let enqueue_id = enqueue.join().expect("enqueue thread").unwrap();
        let report = reconcile.join().expect("reconcile thread").unwrap();
        assert!(report.errors.is_empty());
        assert!(report.enqueued <= 1);
        assert_eq!(report.marked_completed, 1);
        let stored = ArtifactStore::open(&root, task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(stored.status, TaskStatus::Completed);
        let items = queue_store.list_items().unwrap();
        assert_eq!(
            items
                .iter()
                .filter(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
                .count(),
            1
        );
        let delivery_items = items
            .iter()
            .filter(|item| task_delivery_queue_item_matches(item, task_id))
            .collect::<Vec<_>>();
        assert_eq!(delivery_items.len(), 1);
        assert_eq!(delivery_items[0].id, enqueue_id);
    }

    #[test]
    fn reconcile_pending_delivery_enqueues_and_marks_completed() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);

        let report = reconcile_pending_task_deliveries(&root).unwrap();

        assert_eq!(report.enqueued, 1);
        assert_eq!(report.marked_completed, 1);
        assert!(report.errors.is_empty());
        let stored = ArtifactStore::open(&root, metadata.id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(stored.status, TaskStatus::Completed);
        let items = QueueStore::new(root).list_items().unwrap();
        assert_eq!(
            items
                .iter()
                .filter(|item| task_delivery_queue_item_matches(item, metadata.id))
                .count(),
            1
        );
    }

    #[test]
    fn reconcile_pending_deliveries_skips_unmarked_task_directories() {
        let (_temp, root) = temp_git_repo();
        let legacy_task_dir = tasks_root(&root).join("legacy-task");
        fs::create_dir_all(&legacy_task_dir).unwrap();
        let legacy_metadata_path = task_metadata_path(&legacy_task_dir);
        write_json(&legacy_metadata_path, &json!({ "legacy": true })).unwrap();
        let original = fs::read_to_string(&legacy_metadata_path).unwrap();

        let report = reconcile_pending_task_deliveries(&root).unwrap();

        assert_eq!(report, TaskDeliveryReconciliationReport::default());
        assert_eq!(fs::read_to_string(&legacy_metadata_path).unwrap(), original);
    }

    #[tokio::test]
    async fn checkout_gate_cancel_between_selection_and_claim_wins() {
        let (_temp, root) = temp_git_repo();
        let queue = QueueStore::new(root.clone());
        let id = enqueue_git_command(&root, vec!["status".into()], false).unwrap();
        let executor = QueueExecutor::new(root, HarnessAdapterMap::new());
        let report = executor
            .drain_while(|| {
                queue.cancel_item(id).unwrap();
                true
            })
            .await
            .unwrap();
        assert_eq!(report.processed, 0);
        assert_eq!(
            queue.read_item(id).unwrap().status,
            QueueItemStatus::Cancelled
        );
    }

    #[test]
    fn checkout_gate_migrates_missing_owner_until_cancel_and_release() {
        let (_temp, root) = temp_git_repo();
        fs::create_dir_all(crate::artifacts::tasks_root(&root)).unwrap();
        let task_id = Uuid::new_v4();
        let queue = QueueStore::new(root.clone());
        let item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: "final".into(),
                destination: QueueTaskDeliveryDestination::current_branch_default_push(),
            },
            QueueItemSource::Task { task_id },
        );
        queue.write_item(&item).unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&task_id)
        );
        assert!(crate::checkout_gate::release_orphan(&root, task_id).is_err());
        queue.cancel_item(item.id).unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&task_id)
        );
        crate::checkout_gate::release_orphan(&root, task_id).unwrap();
        assert!(
            !crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&task_id)
        );
        crate::checkout_gate::check_snapshot(&root, &root).unwrap();
    }

    #[test]
    fn checkout_gate_migrates_rework_and_recovers_empty_completion() {
        let (_temp, root) = temp_git_repo();
        let (store, mut metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::Running);
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: "final".into(),
                destination: QueueTaskDeliveryDestination::current_branch_default_push(),
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        item.status = QueueItemStatus::Reworked;
        QueueStore::new(root.clone()).write_item(&item).unwrap();
        assert!(crate::checkout_gate::owns(&root, &metadata).unwrap());
        store
            .set_task_status(&mut metadata, TaskStatus::Completed)
            .unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&metadata.id)
        );
        store.write_final_patch("").unwrap();
        assert!(
            !crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&metadata.id)
        );
        crate::checkout_gate::check_snapshot(&root, &root).unwrap();
    }

    #[test]
    fn checkout_gate_automatic_retirement_preserves_failed_retry() {
        let (_temp, root) = temp_git_repo();
        let (store, mut metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::Completed);
        let id = enqueue_task_commit(&root, metadata.id, "final").unwrap();
        let queue = QueueStore::new(root.clone());
        let mut item = queue.read_item(id).unwrap();
        {
            let _lock = store.acquire_execution_lock().unwrap();
            crate::checkout_gate::admit(&store, &metadata, &Default::default()).unwrap();
            assert!(queue.delivery_execution_busy(&item).unwrap());
            assert!(queue.cancel_item(id).is_err());
            assert!(queue.retry_item(id).is_err());
        }
        item.mark_running();
        queue.write_item(&item).unwrap();
        {
            let _lock = store.acquire_execution_lock().unwrap();
            let error =
                crate::checkout_gate::admit(&store, &metadata, &Default::default()).unwrap_err();
            assert!(error.is::<crate::checkout_gate::Deferred>());
        }
        item.mark_cancelled();
        queue.write_item(&item).unwrap();
        store
            .set_task_status(&mut metadata, TaskStatus::Failed)
            .unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&metadata.id)
        );
        assert!(crate::checkout_gate::owns(&root, &metadata).unwrap());
    }

    #[test]
    fn checkout_gate_recovers_cancel_before_ledger_update() {
        let (_temp, root) = temp_git_repo();
        let (_, metadata) = completed_delivery_reconciliation_fixture(&root, TaskStatus::Completed);
        let queue = QueueStore::new(root.clone());
        let id = enqueue_task_commit(&root, metadata.id, "final").unwrap();
        let mut item = queue.read_item(id).unwrap();
        item.cancelled_by_user = true;
        item.mark_cancelled();
        queue.write_item(&item).unwrap();
        crate::checkout_gate::check_snapshot(&root, &root).unwrap();
        assert!(crate::checkout_gate::cancelled(&root, &metadata).unwrap());
        queue.retry_item(id).unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&metadata.id)
        );
        assert!(crate::checkout_gate::stop(&root, metadata.id).is_err());
        let cutoff = OffsetDateTime::now_utc() + time::Duration::days(1);
        assert_eq!(
            crate::task_runner::cleanup_tasks_older_than(&root, cutoff).unwrap(),
            0
        );
        assert!(
            ArtifactStore::open(&root, metadata.id)
                .unwrap()
                .final_patch_path()
                .exists()
        );
    }

    #[test]
    fn checkout_gate_deleted_unrelated_checkout_does_not_block_migration() {
        let (_temp, root) = temp_git_repo();
        let other = tempfile::tempdir().unwrap();
        let (store, mut metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
        metadata.target = Utf8PathBuf::from_path_buf(other.path().join("deleted")).unwrap();
        store.replace_metadata(&metadata).unwrap();
        crate::checkout_gate::check_snapshot(&root, &root).unwrap();
    }

    #[test]
    fn checkout_gate_deliberate_cancel_survives_reconciliation_and_retry_blocks_again() {
        let (_temp, root) = temp_git_repo();
        let (_, metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
        let queue = QueueStore::new(root.clone());
        let item = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&metadata.id)
        );
        queue.cancel_item(item).unwrap();
        assert_eq!(
            reconcile_pending_task_deliveries(&root).unwrap().enqueued,
            0
        );
        crate::checkout_gate::check_snapshot(&root, &root).unwrap();
        assert!(
            !crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&metadata.id)
        );
        assert!(enqueue_task_delivery_from_metadata(&root, &metadata, "final").is_err());
        let replacement = enqueue_task_commit(&root, metadata.id, "final").unwrap();
        assert!(queue.retry_item(item).is_err());
        queue.cancel_item(item).unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&metadata.id)
        );
        queue.cancel_item(replacement).unwrap();
        queue.retry_item(item).unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&metadata.id)
        );
    }

    #[test]
    fn reconcile_pending_delivery_with_cancelled_item_reenqueues_delivery() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
        let queue_store = QueueStore::new(root.clone());
        let mut prior = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        prior.status = QueueItemStatus::Cancelled;
        queue_store.write_item(&prior).unwrap();

        let report = reconcile_pending_task_deliveries(&root).unwrap();

        assert_eq!(report.enqueued, 1);
        assert_eq!(report.marked_completed, 1);
        assert_eq!(report.skipped_prior_delivery, 0);
        let stored = ArtifactStore::open(&root, metadata.id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(stored.status, TaskStatus::Completed);
        assert_eq!(queue_store.list_items().unwrap().len(), 3);
    }

    #[test]
    fn reconcile_pending_delivery_with_existing_item_completes_without_duplicate() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::CompletedPendingDelivery);
        let queue_store = QueueStore::new(root.clone());
        let prior = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        queue_store.write_item(&prior).unwrap();

        let report = reconcile_pending_task_deliveries(&root).unwrap();

        assert_eq!(report.enqueued, 0);
        assert_eq!(report.marked_completed, 1);
        assert_eq!(report.skipped_prior_delivery, 1);
        let stored = ArtifactStore::open(&root, metadata.id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(stored.status, TaskStatus::Completed);
        assert_eq!(queue_store.list_items().unwrap().len(), 1);
    }

    #[test]
    fn reconcile_ignores_completed_delivery_without_pending_status() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) =
            completed_delivery_reconciliation_fixture(&root, TaskStatus::Completed);

        let report = reconcile_pending_task_deliveries(&root).unwrap();

        assert_eq!(report.enqueued, 0);
        assert_eq!(report.marked_completed, 0);
        assert_eq!(report.skipped_prior_delivery, 0);
        assert!(report.errors.is_empty());
        let stored = ArtifactStore::open(&root, metadata.id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(stored.status, TaskStatus::Completed);
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn enqueue_task_commit_copies_task_step_warnings() {
        let (_temp, root) = temp_git_repo();
        let step = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.steps = vec![crate::artifacts::StepTaskMetadata::pending(&step)];
        metadata.steps[0]
            .warnings
            .push("read-only step changed files".to_owned());
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
        fs::write(
            store.final_patch_path(),
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();

        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let items = QueueStore::new(root).list_items().unwrap();
        let apply = items
            .iter()
            .find(|item| matches!(item.kind, QueueItemKind::TaskDelivery { .. }))
            .expect("task apply item");
        assert_eq!(apply.warnings, ["read-only step changed files"]);
        assert!(!apply.needs_confirmation());
    }

    #[test]
    fn enqueue_task_commit_drops_obsolete_codex_trust_warning() {
        let (_temp, root) = temp_git_repo();
        write_codex_trust_queue_config(
            &root,
            r#"{
                "harness_profiles": {
                    "danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "plan": "danger"
                }
            }"#,
        );
        let config = load_validated_forgra_config(&root).unwrap();
        let warning = crate::codex_trust::evaluate_codex_trust(&root, &config)
            .unwrap()
            .role_warning(HarnessRole::WorkflowPlan)
            .unwrap();
        crate::codex_trust::trust_codex_profile(&root, &config, "danger").unwrap();
        let step = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.steps = vec![crate::artifacts::StepTaskMetadata::pending(&step)];
        metadata.steps[0].warnings = vec![warning, "read-only step changed files".to_owned()];
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
        fs::write(
            store.final_patch_path(),
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();

        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let items = QueueStore::new(root).list_items().unwrap();
        let apply = items
            .iter()
            .find(|item| matches!(item.kind, QueueItemKind::TaskDelivery { .. }))
            .expect("task apply item");
        assert_eq!(apply.warnings, ["read-only step changed files"]);
    }

    #[test]
    fn scrub_obsolete_codex_trust_warnings_preserves_current_role_and_unrelated_warnings() {
        let (_temp, root) = temp_git_repo();
        write_codex_trust_queue_config(
            &root,
            r#"{
                "harness_profiles": {
                    "plan-danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    },
                    "review-danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "plan": "plan-danger",
                    "review": "review-danger"
                }
            }"#,
        );
        let config = load_validated_forgra_config(&root).unwrap();
        let before = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
        let plan_warning = before.role_warning(HarnessRole::WorkflowPlan).unwrap();
        let review_warning = before.role_warning(HarnessRole::ReviewHigh).unwrap();
        crate::codex_trust::trust_codex_profile(&root, &config, "plan-danger").unwrap();
        let evaluation = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
        let store = QueueStore::new(root);
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        item.status = QueueItemStatus::Succeeded;
        item.phase = QueuePhase::Completed;
        item.warnings = vec![
            plan_warning,
            "unrelated warning".to_owned(),
            review_warning.clone(),
        ];
        let item_id = item.id;
        store.write_item(&item).unwrap();

        assert_eq!(
            store
                .scrub_obsolete_codex_trust_warnings(&evaluation)
                .unwrap(),
            1
        );

        let stored = store.read_item(item_id).unwrap();
        assert_eq!(stored.status, QueueItemStatus::Succeeded);
        assert_eq!(
            stored.warnings,
            ["unrelated warning".to_owned(), review_warning]
        );
    }

    #[test]
    fn scrub_obsolete_codex_trust_warnings_skips_when_queue_drain_is_busy() {
        let (_temp, root) = temp_git_repo();
        write_codex_trust_queue_config(
            &root,
            r#"{
                "harness_profiles": {
                    "danger": {
                        "harness": "codex",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "plan": "danger"
                }
            }"#,
        );
        let config = load_validated_forgra_config(&root).unwrap();
        let before = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
        let warning = before.role_warning(HarnessRole::WorkflowPlan).unwrap();
        crate::codex_trust::trust_codex_profile(&root, &config, "danger").unwrap();
        let evaluation = crate::codex_trust::evaluate_codex_trust(&root, &config).unwrap();
        let store = QueueStore::new(root);
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        item.warnings = vec![warning.clone()];
        let item_id = item.id;
        store.write_item(&item).unwrap();
        write_test_drain_lock(
            &store,
            json!({
                "pid": std::process::id(),
                "started_at": format_lock_timestamp(OffsetDateTime::now_utc()),
                "token": "busy-test"
            }),
        );

        assert_eq!(
            store
                .scrub_obsolete_codex_trust_warnings(&evaluation)
                .unwrap(),
            0
        );

        let stored = store.read_item(item_id).unwrap();
        assert_eq!(stored.warnings, [warning]);
        assert!(store.drain_lock_path().exists());
    }

    #[test]
    fn enqueue_task_commit_rejects_legacy_read_only_warning_without_override() {
        let (_temp, root) = temp_git_repo();
        let step = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.set_test_graph(WorkflowGraph::new(vec![step.clone()]).unwrap());
        metadata.steps = vec![crate::artifacts::StepTaskMetadata::pending(&step)];
        metadata.steps[0].warnings.push(
            "read-only step 'tests' modified git-visible files in the workflow worktree: 1 created, 0 modified, 0 deleted"
                .to_owned(),
        );
        ArtifactStore::create(&root, &metadata).unwrap();

        let error = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap_err();

        assert!(format!("{error:#}").contains("read-only mutation warnings"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn enqueue_task_commit_copies_read_only_warning_with_override() {
        let (_temp, root) = temp_git_repo();
        let step = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap()
        .with_allow_read_only_mutations(true);
        let warning =
            "read-only step 'tests' modified git-visible files in the workflow worktree: 1 created, 0 modified, 0 deleted"
                .to_owned();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.set_test_graph(WorkflowGraph::new(vec![step.clone()]).unwrap());
        metadata.steps = vec![crate::artifacts::StepTaskMetadata::pending(&step)];
        metadata.steps[0].warnings.push(warning.clone());
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
        fs::write(
            store.final_patch_path(),
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();

        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let items = QueueStore::new(root).list_items().unwrap();
        let apply = items
            .iter()
            .find(|item| matches!(item.kind, QueueItemKind::TaskDelivery { .. }))
            .expect("task apply item");
        assert_eq!(apply.warnings, [warning]);
    }

    #[test]
    fn enqueue_task_commit_rejects_incomplete_workflow_task() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Running;
        ArtifactStore::create(&root, &metadata).unwrap();

        let error = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap_err();

        assert!(format!("{error:#}").contains("not ready for delivery"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn enqueue_task_commit_rejects_missing_task_without_queue_item() {
        let (_temp, root) = temp_git_repo();
        let task_id = Uuid::new_v4();

        let error = enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap_err();

        assert!(format!("{error:#}").contains("task"));
        assert!(format!("{error:#}").contains("missing"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn enqueue_task_delivery_rejects_patchless_completed_workflow_without_queue_item() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        ArtifactStore::create(&root, &metadata).unwrap();

        let commit_error =
            enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
                .unwrap_err();
        assert!(format!("{commit_error:#}").contains("deliverable final.patch"));
        assert!(
            QueueStore::new(root.clone())
                .list_items()
                .unwrap()
                .is_empty()
        );

        let pr_error = enqueue_task_pr(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/patchless".to_owned()),
            Some("main".to_owned()),
        )
        .unwrap_err();
        assert!(format!("{pr_error:#}").contains("deliverable final.patch"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn enqueue_rejects_child_subtask_for_commit_and_pr() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.parent_subtask = Some(crate::artifacts::TaskParentSubtask {
            parent_task_id: Uuid::new_v4(),
            index: 1,
            total: 2,
            title: "child".to_owned(),
            previous_sibling_id: None,
        });
        ArtifactStore::create(&root, &metadata).unwrap();

        let step = crate::artifacts::FINAL_PATCH_SELECTOR;
        let commit = enqueue_task_commit(&root, metadata.id, step).unwrap_err();
        assert!(format!("{commit:#}").contains("child subtask patches"));

        let pr = enqueue_task_pr(
            &root,
            metadata.id,
            step,
            Some("forgra/subtask-child".to_owned()),
            Some("main".to_owned()),
        )
        .unwrap_err();
        assert!(format!("{pr:#}").contains("child subtask patches"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn enqueue_task_commit_rejects_incomplete_subtask_group_parent() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.clone(),
            None,
            TaskKind::SubtaskGroup {
                title: "parent".to_owned(),
            },
            1,
        );
        metadata.status = TaskStatus::Running;
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
        fs::write(
            store.final_patch_path(),
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();

        let error = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap_err();

        assert!(format!("{error:#}").contains("after all child subtasks complete"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn enqueue_task_commit_rejects_completed_subtask_group_parent_without_final_patch() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.clone(),
            None,
            TaskKind::SubtaskGroup {
                title: "parent".to_owned(),
            },
            1,
        );
        metadata.status = TaskStatus::Completed;
        ArtifactStore::create(&root, &metadata).unwrap();

        let error = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap_err();

        assert!(format!("{error:#}").contains("before a parent final patch exists"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn enqueue_task_commit_accepts_completed_subtask_group_parent_with_final_patch() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.clone(),
            None,
            TaskKind::SubtaskGroup {
                title: "parent".to_owned(),
            },
            1,
        );
        metadata.status = TaskStatus::Completed;
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
        fs::write(
            store.final_patch_path(),
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();

        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let items = QueueStore::new(root).list_items().unwrap();
        assert_eq!(items.len(), 2);
        assert!(matches!(items[0].kind, QueueItemKind::RemoteSync { .. }));
        assert!(matches!(items[1].kind, QueueItemKind::TaskDelivery { .. }));
    }

    #[test]
    fn enqueue_task_pr_rejects_incomplete_subtask_group_parent() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.clone(),
            None,
            TaskKind::SubtaskGroup {
                title: "parent".to_owned(),
            },
            1,
        );
        metadata.status = TaskStatus::WaitingForDependencies;
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
        fs::write(
            store.final_patch_path(),
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();

        let error = enqueue_task_pr(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/subtask-parent".to_owned()),
            Some("main".to_owned()),
        )
        .unwrap_err();

        assert!(format!("{error:#}").contains("after all child subtasks complete"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[tokio::test]
    async fn task_delivery_executor_blocks_child_subtask_item_created_directly() {
        let (_temp, root) = temp_git_repo();
        let (store, mut metadata) = completed_task_delivery_fixture(&root, "run side\n");
        metadata.parent_subtask = Some(crate::artifacts::TaskParentSubtask {
            parent_task_id: Uuid::new_v4(),
            index: 1,
            total: 2,
            title: "child".to_owned(),
            previous_sibling_id: None,
        });
        store.replace_metadata(&metadata).unwrap();
        let queue_store = QueueStore::new(root.clone());
        let item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        queue_store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked child apply item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("child subtask patches"))
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "initial\n"
        );
    }

    #[tokio::test]
    async fn task_pr_executor_cancels_obsolete_incomplete_subtask_group_item_created_directly() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.clone(),
            None,
            TaskKind::SubtaskGroup {
                title: "parent".to_owned(),
            },
            1,
        );
        metadata.status = TaskStatus::Running;
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
        fs::write(
            store.final_patch_path(),
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();
        let queue_store = QueueStore::new(root.clone());
        let item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::PullRequest {
                    branch: None,
                    base_branch: None,
                },
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        let item_id = item.id;
        queue_store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        let cancelled = queue_store.read_item(item_id).unwrap();
        assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
        assert!(
            cancelled
                .warnings
                .iter()
                .any(|warning| warning.contains("not delivery-ready"))
        );
    }

    #[tokio::test]
    async fn stale_task_delivery_for_running_workflow_is_cancelled() {
        let (_temp, root) = temp_git_repo();
        let (store, mut metadata) = completed_task_delivery_fixture(&root, "run side\n");
        metadata.status = TaskStatus::Running;
        store.replace_metadata(&metadata).unwrap();
        let queue_store = QueueStore::new(root.clone());
        let item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        let item_id = item.id;
        queue_store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.blocked.is_none());
        let cancelled = queue_store.read_item(item_id).unwrap();
        assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
        assert!(
            cancelled
                .warnings
                .iter()
                .any(|warning| warning.contains("not delivery-ready"))
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "initial\n"
        );
    }

    #[tokio::test]
    async fn stale_task_delivery_for_missing_task_is_blocked() {
        for destination in [
            QueueTaskDeliveryDestination::CurrentBranch { push: None },
            QueueTaskDeliveryDestination::PullRequest {
                branch: Some("forgra/missing-task".to_owned()),
                base_branch: Some("main".to_owned()),
            },
        ] {
            let (_temp, root) = temp_git_repo();
            let task_id = Uuid::new_v4();
            let queue_store = QueueStore::new(root.clone());
            let item = QueueItem::new(
                QueueItemKind::TaskDelivery {
                    task_id,
                    step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                    destination: destination.clone(),
                },
                QueueItemSource::Task { task_id },
            );
            let item_id = item.id;
            queue_store.write_item(&item).unwrap();

            let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
                .drain()
                .await
                .unwrap();

            assert_eq!(report.processed, 1, "{destination:?}");
            let blocked = report
                .blocked
                .unwrap_or_else(|| panic!("missing task should block {destination:?}"));
            assert_eq!(blocked.id, item_id);
            assert_eq!(blocked.status, QueueItemStatus::Blocked);
            assert!(
                blocked
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("missing"))
            );
            let stored = queue_store.read_item(item_id).unwrap();
            assert_eq!(stored.status, QueueItemStatus::Blocked);
        }
    }

    #[test]
    fn enqueue_task_commit_ignores_reworked_prior_apply_item() {
        let (_temp, root) = temp_git_repo();
        let (_task_store, metadata) = completed_task_delivery_fixture(&root, "fresh delivery\n");
        let task_id = metadata.id;
        let store = QueueStore::new(root.clone());
        let mut reworked = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: "implement".to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        reworked.status = QueueItemStatus::Reworked;
        reworked.phase = QueuePhase::Completed;
        let reworked_id = reworked.id;
        store.write_item(&reworked).unwrap();

        let fresh_id =
            enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        assert_ne!(fresh_id, reworked_id);
        let items = store.list_items().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(
            items
                .iter()
                .filter(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
                .count(),
            1
        );
        let apply_items = items
            .iter()
            .filter(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id)
            })
            .collect::<Vec<_>>();
        assert_eq!(apply_items.len(), 2);
        assert!(
            apply_items
                .iter()
                .any(|item| { item.id == reworked_id && item.status == QueueItemStatus::Reworked })
        );
        let fresh = apply_items
            .iter()
            .find(|item| item.id == fresh_id)
            .expect("fresh task apply item");
        assert_eq!(fresh.status, QueueItemStatus::Pending);
        assert_eq!(fresh.phase, QueuePhase::Queued);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[test]
    fn enqueue_task_commit_rejects_blocked_and_succeeded_delivery_duplicates() {
        for status in [QueueItemStatus::Pending, QueueItemStatus::Running] {
            let (_temp, root) = temp_git_repo();
            let (_task_store, metadata) = completed_task_delivery_fixture(&root, "duplicate\n");
            let task_id = metadata.id;
            let store = QueueStore::new(root.clone());
            let mut existing = QueueItem::new(
                QueueItemKind::TaskDelivery {
                    task_id,
                    step: "implement".to_owned(),
                    destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
                },
                QueueItemSource::Task { task_id },
            );
            existing.status = status;
            let existing_id = existing.id;
            store.write_item(&existing).unwrap();

            let queued_id =
                enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
                    .unwrap();

            assert_eq!(queued_id, existing_id);
            assert_eq!(store.list_items().unwrap().len(), 1);
        }

        for status in [
            QueueItemStatus::Succeeded,
            QueueItemStatus::Failed,
            QueueItemStatus::Blocked,
            QueueItemStatus::Conflict,
            QueueItemStatus::ConfirmationRequired,
            QueueItemStatus::Interrupted,
        ] {
            let (_temp, root) = temp_git_repo();
            let (_task_store, metadata) = completed_task_delivery_fixture(&root, "duplicate\n");
            let task_id = metadata.id;
            let store = QueueStore::new(root.clone());
            let mut existing = QueueItem::new(
                QueueItemKind::TaskDelivery {
                    task_id,
                    step: "implement".to_owned(),
                    destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
                },
                QueueItemSource::Task { task_id },
            );
            existing.status = status;
            if status == QueueItemStatus::Succeeded {
                existing.phase = QueuePhase::Completed;
            }
            store.write_item(&existing).unwrap();

            let error = enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR)
                .unwrap_err();
            let message = format!("{error:#}");
            if status == QueueItemStatus::Succeeded {
                assert!(message.contains("succeeded but task delivery metadata is missing"));
            } else {
                assert!(message.contains("already has blocked delivery queue item"));
            }
            assert_eq!(store.list_items().unwrap().len(), 1);
        }
    }

    #[test]
    fn cancelling_active_task_delivery_errors_when_matching_item_is_running() {
        let (_temp, root) = temp_git_repo();
        let task_id = Uuid::new_v4();
        let store = QueueStore::new(root.clone());
        let mut running = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        running.status = QueueItemStatus::Running;
        let running_id = running.id;
        store.write_item(&running).unwrap();

        let pending = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::PullRequest {
                    branch: None,
                    base_branch: None,
                },
            },
            QueueItemSource::Task { task_id },
        );
        let pending_id = pending.id;
        store.write_item(&pending).unwrap();

        let error =
            cancel_active_task_delivery_items_for_task(&root, task_id, "stale patch").unwrap_err();

        assert!(format!("{error:#}").contains("delivery queue item(s) are running"));
        assert_eq!(
            store.read_item(running_id).unwrap().status,
            QueueItemStatus::Running
        );
        assert_eq!(
            store.read_item(pending_id).unwrap().status,
            QueueItemStatus::Pending
        );
    }

    #[test]
    fn enqueue_git_items_write_initial_logs() {
        let (_temp, root) = temp_git_repo();
        let git_id = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
        let commit_id = enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();
        let store = QueueStore::new(root);

        assert_eq!(store.read_logs(git_id).unwrap(), "queued git command\n");
        assert_eq!(
            store.read_logs(commit_id).unwrap(),
            "queued selected-path commit\n"
        );
    }

    #[test]
    fn queue_append_log_redacts_secret_values() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root);
        let id = Uuid::new_v4();

        store
            .append_log(
                id,
                "remote output Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz1234567890",
            )
            .unwrap();

        let logs = store.read_logs(id).unwrap();
        assert_eq!(logs, "remote output Authorization: Bearer [REDACTED]\n");
        assert!(!logs.contains("ghp_abcdefghijklmnopqrstuvwxyz1234567890"));
    }

    #[test]
    fn queue_write_item_redacts_git_command_args_in_item_json() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root);
        let token = "ghp_abcdefghijklmnopqrstuvwxyz1234567890";
        let item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec![
                    "-c".to_owned(),
                    format!("http.extraHeader=Authorization: Bearer {token}"),
                    "fetch".to_owned(),
                    format!("https://{token}@github.com/owner/repo.git"),
                ],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: format!("/git fetch https://{token}@github.com/owner/repo.git"),
            },
        );
        let item_id = item.id;

        store.write_item(&item).unwrap();

        let item_json = fs::read_to_string(store.item_path(item_id)).unwrap();
        assert!(!item_json.contains(token));
        assert!(item_json.contains("http.extraHeader=Authorization: Bearer [REDACTED]"));
        assert!(item_json.contains("https://[REDACTED]@github.com/owner/repo.git"));

        let stored = store.read_item(item_id).unwrap();
        let QueueItemKind::GitCommand { args, .. } = stored.kind else {
            panic!("expected git command item");
        };
        assert_eq!(
            args,
            vec![
                "-c".to_owned(),
                "http.extraHeader=Authorization: Bearer [REDACTED]".to_owned(),
                "fetch".to_owned(),
                "https://[REDACTED]@github.com/owner/repo.git".to_owned(),
            ]
        );
    }

    #[test]
    fn queue_blocked_item_from_item_redacts_command_title_and_error() {
        let token = "ghp_abcdefghijklmnopqrstuvwxyz1234567890";
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec![
                    "-c".to_owned(),
                    format!("http.extraHeader=Authorization: Bearer {token}"),
                    "fetch".to_owned(),
                    "https://user:password@example.com/owner/repo.git".to_owned(),
                ],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git fetch".to_owned(),
            },
        );
        item.status = QueueItemStatus::Failed;
        item.phase = QueuePhase::RunningGit;
        item.error = Some(format!(
            "git command failed: Authorization: Bearer {token}\nhttps://user:password@example.com/owner/repo.git"
        ));

        let blocked = QueueBlockedItem::from_item(&item);

        assert!(blocked.title.contains("Authorization: Bearer [REDACTED]"));
        assert!(
            blocked
                .title
                .contains("https://[REDACTED]@example.com/owner/repo.git")
        );
        assert!(!blocked.title.contains(token));
        assert!(!blocked.title.contains("user:password"));
        let error = blocked.error.as_deref().expect("blocked error");
        assert!(error.contains("Authorization: Bearer [REDACTED]"));
        assert!(error.contains("https://[REDACTED]@example.com/owner/repo.git"));
        assert!(!error.contains(token));
        assert!(!error.contains("user:password"));
    }

    #[tokio::test]
    async fn drain_reports_existing_blocker_before_pending_items() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let now = OffsetDateTime::now_utc();
        let mut blocked = QueueItem::new(
            QueueItemKind::RemoteSync {
                reason: "before apply".to_owned(),
                allow_dirty: false,
            },
            QueueItemSource::System {
                reason: "test".to_owned(),
            },
        );
        blocked.status = QueueItemStatus::Conflict;
        blocked.phase = QueuePhase::Rebase;
        blocked.error = Some("remote rebase conflicted".to_owned());
        blocked.created_at = now;
        blocked.updated_at = now;
        let blocked_id = blocked.id;
        store.write_item(&blocked).unwrap();

        let mut pending = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "status".to_owned(),
            },
        );
        pending.created_at = now + ::time::Duration::seconds(1);
        pending.updated_at = pending.created_at;
        let pending_id = pending.id;
        store.write_item(&pending).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 0);
        let blocker = report.blocked.unwrap();
        assert_eq!(blocker.id, blocked_id);
        assert_eq!(blocker.status, QueueItemStatus::Conflict);
        assert_eq!(blocker.phase, QueuePhase::Rebase);
        assert_eq!(blocker.error.as_deref(), Some("remote rebase conflicted"));
        assert_eq!(
            store.read_item(pending_id).unwrap().status,
            QueueItemStatus::Pending
        );
    }

    #[tokio::test]
    async fn drain_rechecks_permission_before_starting_newly_enqueued_item() {
        use std::sync::atomic::AtomicBool;

        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let first = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
        let available = Arc::new(AtomicBool::new(true));
        let gate = available.clone();
        let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .with_before_execute_item(move |item| {
                if item.id == first {
                    gate.store(false, Ordering::Release);
                    enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
                }
            });
        let can_start = || available.load(Ordering::Acquire);
        let report = executor.drain_while(can_start).await.unwrap();
        assert_eq!(report.processed, 1);
        assert_eq!(
            store.read_item(first).unwrap().status,
            QueueItemStatus::Succeeded
        );
        let pending = store
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| item.id != first)
            .unwrap();
        assert_eq!(pending.status, QueueItemStatus::Pending);
        assert!(pending.started_at.is_none());
        assert_eq!(executor.drain_while(can_start).await.unwrap().processed, 0);

        available.store(true, Ordering::Release);
        assert_eq!(executor.drain_while(can_start).await.unwrap().processed, 1);
        assert_eq!(
            store.read_item(pending.id).unwrap().status,
            QueueItemStatus::Succeeded
        );
    }

    #[tokio::test]
    async fn successful_drain_reports_processed_items_without_blocker() {
        let (_temp, root) = temp_git_repo();
        enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

        let report = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.blocked.is_none());
    }

    #[tokio::test]
    async fn high_risk_git_checkout_waits_for_confirmation_without_running() {
        let (_temp, root) = temp_git_repo();
        fs::write(root.join("README.md"), "dirty\n").unwrap();
        let store = QueueStore::new(root.clone());
        let item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["checkout".to_owned(), "--".to_owned(), ".".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        let item_id = item.id;
        store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        let blocker = report.blocked.expect("checkout waits for confirmation");
        assert_eq!(blocker.id, item_id);
        assert_eq!(blocker.status, QueueItemStatus::ConfirmationRequired);
        assert_eq!(blocker.phase, QueuePhase::WaitingForConfirmation);
        assert_eq!(
            blocker.error.as_deref(),
            Some("high-risk git command requires explicit confirmation")
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "dirty\n"
        );

        let stored = store.read_item(item_id).unwrap();
        assert_eq!(stored.status, QueueItemStatus::ConfirmationRequired);
        assert_eq!(stored.phase, QueuePhase::WaitingForConfirmation);
        assert!(!stored.confirmed);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn issue_delivery_defaults_to_pushing_the_current_branch() {
        use crate::runtime_config::tui_document::read_remote_push_after_task_delivery;

        let (_temp, root) = temp_git_repo();
        let remote = configure_local_origin(&root);
        run_git_checked_at(&root, ["push", "-u", "origin", "HEAD"]).unwrap();
        let branch = current_branch(&root);
        let original = GitRepo::require(&root).unwrap().head_sha().unwrap();
        run_git_checked_at(&root, ["checkout", "-b", "unrelated"]).unwrap();
        run_git_checked_at(&root, ["push", "origin", "unrelated"]).unwrap();
        commit_readme(
            &root,
            "private local change\n",
            "Keep unrelated commit local",
        );
        run_git_checked_at(&root, ["checkout", &branch]).unwrap();
        run_git_checked_at(&root, ["config", "push.default", "matching"]).unwrap();
        fs::write(
            forgra_root(&root).join("tui.json"),
            r#"{"connectors":{"code_hosts":{"github":{"enabled":true,"provider":"github","repo":"owner/repo"}}}}"#,
        )
        .unwrap();
        let (store, mut metadata) = completed_task_delivery_fixture(&root, "issue change\n");
        metadata.tracker_source = Some(TrackerItemSource {
            connector_id: Some("issues".to_owned()),
            provider: TrackerProvider::GitHub,
            remote_id: "1001".to_owned(),
            remote_key: "42".to_owned(),
            url: "https://github.com/owner/repo/issues/42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
        });
        store.replace_metadata(&metadata).unwrap();
        let first_item = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
        let enqueue_root = root.clone();
        let api = Arc::new(CapturingGitHubApiForQueue::default());
        let report =
            QueueExecutor::new(root.clone(), commit_message_adapters("Deliver issue", None))
                .with_before_execute_item(move |item| {
                    if item.id == first_item {
                        enqueue_task_delivery_from_metadata(
                            &enqueue_root,
                            &metadata,
                            crate::artifacts::FINAL_PATCH_SELECTOR,
                        )
                        .unwrap();
                    }
                })
                .with_github_api(api.clone())
                .with_options(QueueExecutorOptions {
                    remote_push_after_task_delivery: read_remote_push_after_task_delivery(&root)
                        .unwrap(),
                    ..QueueExecutorOptions::default()
                })
                .drain()
                .await
                .unwrap();

        assert!(report.blocked.is_none(), "{report:?}");
        assert!(api.payloads().is_empty());
        let delivered = store.read_metadata().unwrap();
        assert!(delivered.pull_request.is_none());
        assert_eq!(
            run_git_at(&remote, ["rev-parse", "refs/heads/unrelated"])
                .unwrap()
                .trim(),
            original
        );
        let sha = delivered.git_commit.unwrap().sha;
        assert_eq!(current_branch(&root), branch);
        assert_eq!(GitRepo::require(&root).unwrap().head_sha().unwrap(), sha);
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "issue change\n"
        );
        assert_eq!(
            run_git_at(&remote, ["rev-parse", &format!("refs/heads/{branch}")])
                .unwrap()
                .trim(),
            sha
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn disabled_remote_push_option_creates_no_push_item() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "no push\n");
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Apply without push",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let items = QueueStore::new(root).list_items().unwrap();
        assert!(
            items
                .iter()
                .all(|item| !matches!(item.kind, QueueItemKind::RemotePush { .. }))
        );
    }

    #[tokio::test]
    async fn duplicate_task_delivery_after_existing_commit_is_noop() {
        let (_temp, root) = temp_git_repo();
        let (task_store, mut metadata) =
            completed_task_delivery_fixture(&root, "already delivered\n");
        let delivered_sha = GitRepo::require(&root).unwrap().head_sha().unwrap();
        metadata.git_commit = Some(TaskGitCommit {
            sha: delivered_sha,
            subject: Some("Already delivered".to_owned()),
            branch: None,
            committed_at: OffsetDateTime::now_utc(),
        });
        task_store.replace_metadata(&metadata).unwrap();

        let queue_store = QueueStore::new(root.clone());
        let item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        let item_id = item.id;
        queue_store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.blocked.is_none());
        let stored = queue_store.read_item(item_id).unwrap();
        assert_eq!(stored.status, QueueItemStatus::Succeeded);
        assert!(stored.warnings.iter().any(|warning| {
            warning.contains("already delivered") && warning.contains("duplicate queue item")
        }));
        assert!(
            queue_store
                .read_logs(item_id)
                .unwrap()
                .contains("skipping duplicate queue item")
        );
    }

    #[test]
    fn task_commit_delivery_push_setting_overrides_global_push_default() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let task_id = Uuid::new_v4();
        let repo = GitRepo::require(&root).unwrap();
        let commit = repo.head_sha().unwrap();

        let explicit_off = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: Some(false) },
            },
            QueueItemSource::Task { task_id },
        );
        store.write_item(&explicit_off).unwrap();
        QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .with_options(QueueExecutorOptions {
                remote_push_after_task_delivery: true,
                ..QueueExecutorOptions::default()
            })
            .record_delivery_push(&explicit_off, &commit)
            .unwrap();
        assert!(
            store
                .list_items()
                .unwrap()
                .iter()
                .all(|item| !matches!(item.kind, QueueItemKind::RemotePush { .. }))
        );

        store.cancel_item(explicit_off.id).unwrap();
        let mut explicit_on = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: Some(true) },
            },
            QueueItemSource::Task { task_id },
        );
        explicit_on.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            target_head_ref: Some("refs/heads/main".to_owned()),
            ..Default::default()
        });
        let explicit_on_id = explicit_on.id;
        store.write_item(&explicit_on).unwrap();
        QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .record_delivery_push(&explicit_on, &commit)
            .unwrap();
        let items = store.list_items().unwrap();
        assert!(items.iter().any(|item| {
            matches!(
                item.kind,
                QueueItemKind::RemotePush {
                    task_id: item_task_id,
                    apply_item_id, ..
                } if item_task_id == task_id && apply_item_id == explicit_on_id
            )
        }));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn enabled_remote_push_option_inserts_push_after_task_delivery_before_later_work() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let (_, metadata) = completed_task_delivery_fixture(&root, "delivered change\n");
        let task_id = metadata.id;
        let now = OffsetDateTime::now_utc();
        let mut apply = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        apply.created_at = now;
        apply.updated_at = now;
        store.write_item(&apply).unwrap();
        let mut later = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        later.created_at = now + time::Duration::seconds(10);
        later.updated_at = later.created_at;
        store.write_item(&later).unwrap();
        assert!(
            crate::checkout_gate::live_owner_ids(&root, &root)
                .unwrap()
                .contains(&task_id)
        );

        let report =
            QueueExecutor::new(root.clone(), commit_message_adapters("Deliver task", None))
                .with_options(QueueExecutorOptions {
                    remote_push_after_task_delivery: true,
                    ..QueueExecutorOptions::default()
                })
                .drain()
                .await
                .unwrap();

        assert_eq!(report.processed, 2);
        assert_eq!(report.blocked.unwrap().phase, QueuePhase::Pushing);
        crate::checkout_gate::check_snapshot(&root, &root).unwrap();
        let items = QueueStore::new(root).list_items().unwrap();
        assert!(matches!(items[0].kind, QueueItemKind::TaskDelivery { .. }));
        assert!(matches!(
            items[1].kind,
            QueueItemKind::RemotePush {
                task_id: item_task_id,
                apply_item_id, ..
            } if item_task_id == task_id && apply_item_id == apply.id
        ));
        assert!(matches!(items[2].kind, QueueItemKind::GitCommand { .. }));
        assert_eq!(items[1].status, QueueItemStatus::Blocked);
        assert_eq!(items[2].status, QueueItemStatus::Pending);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn remote_push_after_apply_skips_duplicate_active_delivery_item() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let (_, metadata) = completed_task_delivery_fixture(&root, "deliver once\n");
        configure_local_origin(&root);
        let task_id = metadata.id;
        let now = OffsetDateTime::now_utc();
        let mut first = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        first.created_at = now;
        first.updated_at = now;
        let first_id = first.id;
        store.write_item(&first).unwrap();

        let mut duplicate = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        duplicate.created_at = now + time::Duration::seconds(1);
        duplicate.updated_at = duplicate.created_at;
        let duplicate_id = duplicate.id;
        store.write_item(&duplicate).unwrap();

        let report = QueueExecutor::new(root, commit_message_adapters("Deliver task", None))
            .with_options(QueueExecutorOptions {
                remote_push_after_task_delivery: true,
                ..QueueExecutorOptions::default()
            })
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none(), "{report:?}");
        assert_eq!(report.processed, 3);
        let pushes = store
            .list_items()
            .unwrap()
            .into_iter()
            .filter_map(|item| match item.kind {
                QueueItemKind::RemotePush { apply_item_id, .. } => Some(apply_item_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(pushes, vec![first_id]);
        assert!(!pushes.contains(&duplicate_id));
    }

    #[test]
    fn remote_push_after_apply_inserts_new_push_for_reworked_reapply() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let task_id = Uuid::new_v4();
        let now = OffsetDateTime::now_utc();
        let mut reworked = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: "implement".to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        reworked.status = QueueItemStatus::Reworked;
        reworked.phase = QueuePhase::Completed;
        reworked.created_at = now;
        reworked.updated_at = now;
        store.write_item(&reworked).unwrap();

        let mut old_push = QueueItem::new(
            QueueItemKind::RemotePush {
                task_id,
                apply_item_id: reworked.id,
                target: RemotePushTarget::from_delivery("refs/heads/main", &"a".repeat(40)),
            },
            QueueItemSource::System {
                reason: "after delivering task".to_owned(),
            },
        );
        old_push.status = QueueItemStatus::Succeeded;
        old_push.phase = QueuePhase::Completed;
        old_push.created_at = now + time::Duration::seconds(1);
        old_push.updated_at = old_push.created_at;
        store.write_item(&old_push).unwrap();

        let mut fresh = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        fresh.created_at = now + time::Duration::seconds(2);
        fresh.updated_at = fresh.created_at;
        fresh.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            target_head_ref: Some("refs/heads/main".to_owned()),
            ..Default::default()
        });
        let fresh_id = fresh.id;
        store.write_item(&fresh).unwrap();

        let mut later = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "/git".to_owned(),
            },
        );
        later.created_at = now + time::Duration::seconds(3);
        later.updated_at = later.created_at;
        store.write_item(&later).unwrap();

        let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new()).with_options(
            QueueExecutorOptions {
                remote_push_after_task_delivery: true,
                ..QueueExecutorOptions::default()
            },
        );
        let repo = GitRepo::require(&root).unwrap();
        let commit = repo.head_sha().unwrap();
        executor.record_delivery_push(&fresh, &commit).unwrap();
        executor.record_delivery_push(&fresh, &commit).unwrap();

        let items = store.list_items().unwrap();
        let fresh_index = items
            .iter()
            .position(|item| item.id == fresh_id)
            .expect("fresh task apply");
        assert!(matches!(
            items[fresh_index + 1].kind,
            QueueItemKind::RemotePush {
                task_id: item_task_id,
                apply_item_id, ..
            } if item_task_id == task_id && apply_item_id == fresh_id
        ));
        assert_eq!(items[fresh_index + 1].status, QueueItemStatus::Pending);
        assert_eq!(
            items
                .iter()
                .filter(|item| {
                    matches!(
                        item.kind,
                        QueueItemKind::RemotePush {
                            task_id: item_task_id,
                            apply_item_id, ..
                        } if item_task_id == task_id && apply_item_id == fresh_id
                    )
                })
                .count(),
            1
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn remote_push_after_apply_pushes_to_configured_upstream() {
        let (_temp, root) = temp_git_repo();
        let (_remote_temp, remote_root) = temp_utf8_dir();
        run_git_checked_at(&remote_root, ["init", "--bare"]).unwrap();
        run_git_checked_at(&root, ["remote", "add", "origin", remote_root.as_str()]).unwrap();
        run_git_checked_at(
            &root,
            ["push", "-u", "origin", "HEAD:refs/heads/integration"],
        )
        .unwrap();
        run_git_checked_at(&root, ["config", "push.default", "upstream"]).unwrap();
        fs::write(root.join("README.md"), "pushed change\n").unwrap();
        commit_all(&root, "Apply and push");
        let repo = GitRepo::require(&root).unwrap();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.git_commit = Some(TaskGitCommit {
            sha: repo.head_sha().unwrap(),
            subject: Some("Apply and push".to_owned()),
            branch: None,
            committed_at: OffsetDateTime::now_utc(),
        });
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let queue_store = QueueStore::new(root.clone());
        let push = QueueItem::new(
            QueueItemKind::RemotePush {
                task_id: metadata.id,
                apply_item_id: Uuid::new_v4(),
                target: RemotePushTarget::from_delivery(
                    run_git_at(&root, ["symbolic-ref", "HEAD"]).unwrap().trim(),
                    &repo.head_sha().unwrap(),
                ),
            },
            QueueItemSource::System {
                reason: "test".to_owned(),
            },
        );
        let push_id = push.id;
        queue_store.write_item(&push).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.blocked.is_none());
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
        let head = crate::git::run_git_at(&root, ["rev-parse", "HEAD"]).unwrap();
        let upstream = crate::git::run_git_at(&root, ["rev-parse", "@{upstream}"]).unwrap();
        assert_eq!(head.trim(), upstream.trim());
        let push = queue_store.read_item(push_id).unwrap();
        let QueueItemKind::RemotePush { target, .. } = &push.kind else {
            panic!("expected a pinned push target");
        };
        assert_eq!(target.commit, head.trim());
        assert_eq!(
            target.branch,
            PushBranch::Resolved(RemoteBranch {
                remote: "origin".to_owned(),
                branch_ref: "refs/heads/integration".to_owned(),
            })
        );
        assert_eq!(
            run_git_at(
                &remote_root,
                ["for-each-ref", "--format=%(refname)", "refs/heads/"]
            )
            .unwrap()
            .trim(),
            "refs/heads/integration"
        );
        assert_eq!(push.status, QueueItemStatus::Succeeded);
        assert_eq!(push.phase, QueuePhase::Completed);
    }

    #[test]
    fn remote_push_uses_the_delivery_branch_refspec() {
        let (_temp, root) = temp_git_repo();
        configure_local_origin(&root);
        let branch = current_branch(&root);
        run_git_checked_at(
            &root,
            [
                "config",
                "remote.origin.push",
                "refs/heads/*:refs/heads/published/*",
            ],
        )
        .unwrap();
        run_git_checked_at(&root, ["checkout", "-b", "other"]).unwrap();
        let resolved = RemoteBranch::for_delivery(
            &GitRepo::require(&root).unwrap(),
            &format!("refs/heads/{branch}"),
        )
        .unwrap();
        assert_eq!(resolved.remote, "origin");
        assert_eq!(
            resolved.branch_ref,
            format!("refs/heads/published/{branch}")
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[test]
    fn remote_push_blocks_parent_with_unpublished_submodule_commit() {
        let (_temp, root) = temp_git_repo();
        let remote = configure_local_origin(&root);
        let (_sub_temp, submodule_origin) = temp_git_repo();
        run_git_checked_at(
            &root,
            [
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                submodule_origin.as_str(),
                "dependency",
            ],
        )
        .unwrap();
        commit_all(&root, "Add dependency");
        run_git_checked_at(&root, ["push", "-u", "origin", "HEAD"]).unwrap();
        let branch = current_branch(&root);
        let branch_ref = format!("refs/heads/{branch}");
        let repo = GitRepo::require(&root).unwrap();
        let original = repo.head_sha().unwrap();
        let submodule = root.join("dependency");
        run_git_checked_at(
            &submodule,
            [
                "-c",
                "user.name=Test User",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "Unpublished dependency",
            ],
        )
        .unwrap();
        commit_all(&root, "Update dependency");
        run_git_checked_at(&root, ["config", "push.recurseSubmodules", "check"]).unwrap();
        let commit = TaskGitCommit {
            sha: repo.head_sha().unwrap(),
            subject: None,
            branch: None,
            committed_at: OffsetDateTime::now_utc(),
        };
        let target = RemotePushTarget {
            commit: commit.sha.clone(),
            branch: PushBranch::Resolved(RemoteBranch::for_delivery(&repo, &branch_ref).unwrap()),
        };
        let output = target.push(&repo, &commit).unwrap();
        assert!(!output.success, "{output:?}");
        assert_eq!(
            run_git_at(&remote, ["rev-parse", &branch_ref])
                .unwrap()
                .trim(),
            original
        );
        run_git_checked_at(&submodule, ["push", "origin", "HEAD:refs/heads/published"]).unwrap();
        let output = target.push(&repo, &commit).unwrap();
        assert!(output.success, "{output:?}");
        assert_eq!(
            run_git_at(&remote, ["rev-parse", &branch_ref])
                .unwrap()
                .trim(),
            commit.sha
        );
    }

    #[test]
    fn task_branch_delivery_commits_without_touching_target_checkout() {
        let (_temp, root) = temp_utf8_dir();
        let task_id = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa").unwrap();
        let mut metadata = TaskMetadata::new("workflow", root, None, TaskKind::Workflow, 1);
        metadata.id = task_id;

        assert_eq!(
            generated_task_branch(&metadata, "Apply on task branch"),
            "forgra/task-aaaaaaaa"
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[cfg(unix)]
    #[tokio::test]
    async fn alias_target_recovers_isolated_unicode_worktree_and_delivers_through_queue() {
        let (_temp, root) = temp_git_repo();
        let (_aliases, aliases) = temp_utf8_dir();
        let alias = aliases.join("temporary alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let package = "資料 folder";
        let path = format!("{package}/file name.txt");
        fs::create_dir(root.join(package)).unwrap();
        fs::write(root.join(&path), "base\n").unwrap();
        commit_all(&root, "add nested file");
        let target = alias.join(package);
        let repo = GitRepo::require(&target).unwrap();
        let id = Uuid::new_v4();
        let worktree = repo.create_worktree(id, "implement").unwrap();
        let cwd = mirrored_task_process_cwd(&repo.root, &worktree, &target).unwrap();
        assert_eq!(cwd, worktree.join(package));
        fs::write(cwd.join("file name.txt"), "recovered\n").unwrap();
        let snapshot = aliases.join("recovery files");
        fs::create_dir(&snapshot).unwrap();
        crate::git::recovery::capture(&worktree, &snapshot, id).unwrap();
        let restored = repo.create_worktree(id, "restore").unwrap();
        crate::git::recovery::restore(&restored, &snapshot).unwrap();
        crate::git::recovery::release_head(&root, id).unwrap();
        assert_eq!(
            fs::read_to_string(restored.join(&path)).unwrap(),
            "recovered\n"
        );
        assert_eq!(fs::read_to_string(root.join(&path)).unwrap(), "base\n");
        repo.ensure_clean().unwrap();

        let (store, mut metadata) =
            completed_task_delivery_path_fixture(&root, &path, "recovered\n");
        metadata.target = target;
        store
            .write_final_patch(&GitRepo::diff_binary(&restored).unwrap())
            .unwrap();
        store.replace_metadata(&metadata).unwrap();
        enqueue_task_commit_with_delivery(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some(TaskDeliveryOptions::current_branch(false)),
        )
        .unwrap();
        let report =
            QueueExecutor::new(root.clone(), commit_message_adapters("Recover file", None))
                .drain()
                .await
                .unwrap();
        assert!(report.blocked.is_none(), "{report:?}");
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), "recovered\n");
        repo.ensure_clean().unwrap();
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_branch_delivery_pushes_branch_when_enabled() {
        let (_temp, root) = temp_git_repo();
        let target_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let target_branch = current_branch(&root);
        let (_remote_temp, remote_root) = temp_utf8_dir();
        run_git_checked_at(&remote_root, ["init", "--bare"]).unwrap();
        run_git_checked_at(&root, ["remote", "add", "origin", remote_root.as_str()]).unwrap();
        let (store, metadata) = completed_task_delivery_fixture(&root, "pushed task branch\n");
        enqueue_task_commit_with_delivery(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some(TaskDeliveryOptions::task_branch(true)),
        )
        .unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Push task branch",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 2);
        assert!(report.blocked.is_none());
        let delivered = store.read_metadata().unwrap();
        assert_eq!(delivered.status, TaskStatus::Completed);
        assert!(!crate::checkout_gate::owns(&root, &delivered).unwrap());
        let commit = delivered.git_commit.as_ref().expect("task branch commit");
        let branch = commit.branch.as_ref().expect("task branch name");
        assert_eq!(
            crate::git::run_git_at(&remote_root, ["rev-parse", &format!("refs/heads/{branch}")])
                .unwrap()
                .trim(),
            commit.sha
        );
        assert_eq!(
            GitRepo::require(&root).unwrap().head_sha().unwrap(),
            target_head
        );
        assert_eq!(current_branch(&root), target_branch);
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "initial\n"
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn invalid_push_remote_can_be_repaired_after_delivery_on_another_checkout() {
        let (_temp, root) = temp_git_repo();
        let remote = configure_local_origin(&root);
        run_git_checked_at(
            &root,
            ["push", "-u", "origin", "HEAD:refs/heads/integration"],
        )
        .unwrap();
        run_git_checked_at(&root, ["config", "push.default", "upstream"]).unwrap();
        run_git_checked_at(&root, ["config", "remote.pushDefault", "missing"]).unwrap();
        let (tasks, metadata) = completed_task_delivery_fixture(&root, "deliver locally\n");
        let apply_id = enqueue_task_commit_with_delivery(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some(TaskDeliveryOptions::current_branch(true)),
        )
        .unwrap();
        let queue = QueueStore::new(root.clone());
        let report = QueueExecutor::new(
            root.clone(),
            commit_message_adapters("Deliver locally", None),
        )
        .drain()
        .await
        .unwrap();
        let blocked = report.blocked.expect("publication must block");
        assert_eq!(blocked.phase, QueuePhase::Pushing);
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert_eq!(
            queue.read_item(apply_id).unwrap().status,
            QueueItemStatus::Succeeded
        );
        let delivered = tasks.read_metadata().unwrap();
        assert_eq!(delivered.status, TaskStatus::Completed);
        let commit = delivered.git_commit.unwrap().sha;

        run_git_checked_at(&root, ["checkout", "-b", "other-branch"]).unwrap();
        run_git_checked_at(&root, ["config", "--unset", "remote.pushDefault"]).unwrap();
        queue.retry_item(blocked.id).unwrap();
        let retry = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();
        assert!(retry.blocked.is_none(), "{retry:?}");
        assert_eq!(retry.processed, 1);
        assert_eq!(
            run_git_at(
                &remote,
                [
                    "for-each-ref",
                    "--format=%(refname) %(objectname)",
                    "refs/heads/"
                ]
            )
            .unwrap()
            .trim(),
            format!("refs/heads/integration {commit}")
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn remote_push_failure_blocks_and_retry_reruns_only_push() {
        let (_temp, root) = temp_git_repo();
        let branch = current_branch(&root);
        let (task_store, metadata) = completed_task_delivery_fixture(&root, "delivered change\n");
        enqueue_task_commit_with_delivery(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some(TaskDeliveryOptions::current_branch(true)),
        )
        .unwrap();
        let store = QueueStore::new(root.clone());
        let first_report =
            QueueExecutor::new(root.clone(), commit_message_adapters("Deliver task", None))
                .drain()
                .await
                .unwrap();
        let delivered = task_store.read_metadata().unwrap().git_commit.unwrap().sha;
        let blocked = first_report.blocked.expect("blocked push");
        let push_id = blocked.id;
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert_eq!(blocked.phase, QueuePhase::Pushing);
        let first_logs = store.read_logs(push_id).unwrap();
        assert!(first_logs.contains("phase: Pushing"));
        assert!(!first_logs.contains("ApplyingPatch"));

        let (_remote_temp, remote_root) = temp_utf8_dir();
        run_git_checked_at(&remote_root, ["init", "--bare"]).unwrap();
        run_git_checked_at(&root, ["remote", "add", "origin", remote_root.as_str()]).unwrap();
        commit_readme(&root, "later local change\n", "Keep local");
        run_git_checked_at(&root, ["checkout", "-b", "other-branch"]).unwrap();
        run_git_checked_at(&root, ["config", "remote.pushDefault", "other-remote"]).unwrap();
        let mut retry = task_store.read_metadata().unwrap();
        crate::task_runner::archive_previous_delivery(&task_store, &mut retry).unwrap();
        task_store
            .set_task_status(&mut retry, TaskStatus::Running)
            .unwrap();
        store.retry_item(push_id).unwrap();

        let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(retry_report.processed, 1);
        assert!(retry_report.blocked.is_none());
        assert_eq!(
            run_git_at(&remote_root, ["rev-parse", &format!("refs/heads/{branch}")])
                .unwrap()
                .trim(),
            delivered
        );
        assert_eq!(
            run_git_at(
                &remote_root,
                ["for-each-ref", "--format=%(refname)", "refs/heads/"]
            )
            .unwrap()
            .trim(),
            format!("refs/heads/{branch}")
        );
        let final_item = store.read_item(push_id).unwrap();
        assert_eq!(final_item.status, QueueItemStatus::Succeeded);
        assert_eq!(
            store
                .read_logs(push_id)
                .unwrap()
                .matches("phase: Pushing")
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn remote_push_skips_with_warning_when_run_is_not_applied() {
        let (_temp, root) = temp_git_repo();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        ArtifactStore::create(&root, &metadata).unwrap();
        let store = QueueStore::new(root.clone());
        let push = QueueItem::new(
            QueueItemKind::RemotePush {
                task_id: metadata.id,
                apply_item_id: Uuid::new_v4(),
                target: RemotePushTarget::from_delivery("refs/heads/main", &"a".repeat(40)),
            },
            QueueItemSource::System {
                reason: "test".to_owned(),
            },
        );
        let push_id = push.id;
        store.write_item(&push).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.blocked.is_none());
        let item = store.read_item(push_id).unwrap();
        assert_eq!(item.status, QueueItemStatus::Succeeded);
        assert!(item.warnings.iter().any(|warning| {
            warning.contains("remote push skipped") && warning.contains("Completed")
        }));
        assert!(
            store
                .read_logs(push_id)
                .unwrap()
                .contains("remote push skipped")
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn remote_push_option_ignores_manual_git_and_selected_path_commits() {
        let (_temp, root) = temp_git_repo();
        fs::write(root.join("README.md"), "selected path change\n").unwrap();
        enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
        enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Commit selected path",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .with_options(QueueExecutorOptions {
                remote_push_after_task_delivery: true,
                ..QueueExecutorOptions::default()
            })
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 3);
        assert!(report.blocked.is_none());
        let items = QueueStore::new(root).list_items().unwrap();
        assert!(
            items
                .iter()
                .all(|item| !matches!(item.kind, QueueItemKind::RemotePush { .. }))
        );
    }

    fn selected_path_commit_adapters(subject: &str) -> HarnessAdapterMap {
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": subject,
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);
        adapters
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn selected_paths_commit_blocks_unrelated_prestaged_file_without_staging_selection() {
        let (_temp, root) = temp_git_repo();
        fs::write(root.join("README.md"), "selected change\n").unwrap();
        fs::write(root.join("unrelated.txt"), "unrelated\n").unwrap();
        crate::git::run_git_checked_at(&root, ["add", "unrelated.txt"]).unwrap();
        enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked selected-path commit");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("unrelated.txt")),
            "{blocked:?}"
        );
        let status = crate::git::run_git_at(&root, ["status", "--porcelain"]).unwrap();
        assert!(status.contains(" M README.md"), "{status}");
        assert!(status.contains("A  unrelated.txt"), "{status}");
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn selected_paths_commit_stages_and_commits_untracked_file() {
        let (_temp, root) = temp_git_repo();
        fs::write(root.join("new.txt"), "new\n").unwrap();
        enqueue_selected_paths_commit(&root, vec!["new.txt".to_owned()]).unwrap();

        let report = QueueExecutor::new(
            root.clone(),
            selected_path_commit_adapters("Add selected file"),
        )
        .drain()
        .await
        .unwrap();

        assert!(report.blocked.is_none(), "{report:?}");
        let log = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(log.trim(), "Add selected file");
        let status = crate::git::run_git_at(&root, ["status", "--porcelain"]).unwrap();
        assert!(status.trim().is_empty(), "{status}");
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn selected_paths_commit_commits_rename_when_old_and_new_paths_are_selected() {
        let (_temp, root) = temp_git_repo();
        fs::rename(root.join("README.md"), root.join("README-renamed.md")).unwrap();
        enqueue_selected_paths_commit(
            &root,
            vec!["README.md".to_owned(), "README-renamed.md".to_owned()],
        )
        .unwrap();

        let report =
            QueueExecutor::new(root.clone(), selected_path_commit_adapters("Rename readme"))
                .drain()
                .await
                .unwrap();

        assert!(report.blocked.is_none(), "{report:?}");
        let status = crate::git::run_git_at(&root, ["status", "--porcelain"]).unwrap();
        assert!(status.trim().is_empty(), "{status}");
        let changed = crate::git::run_git_at(
            &root,
            [
                "diff-tree",
                "--no-commit-id",
                "--name-status",
                "-r",
                "-M",
                "HEAD",
            ],
        )
        .unwrap();
        assert!(changed.contains("README.md"), "{changed}");
        assert!(changed.contains("README-renamed.md"), "{changed}");
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn selected_paths_commit_handles_staged_removals_and_rename_edits() {
        for rename in [false, true] {
            let (_temp, root) = temp_git_repo();
            let mut paths = vec!["README.md".to_owned()];
            if rename {
                run_git_at(&root, ["mv", "README.md", "new.md"]).unwrap();
                fs::write(root.join("new.md"), "whole file\n").unwrap();
                paths.push("new.md".to_owned());
            } else {
                run_git_at(&root, ["rm", "README.md"]).unwrap();
            }
            enqueue_selected_paths_commit(&root, paths).unwrap();
            let report = QueueExecutor::new(
                root.clone(),
                selected_path_commit_adapters("Remove original readme"),
            )
            .drain()
            .await
            .unwrap();
            assert!(report.blocked.is_none(), "{report:?}");
            assert!(
                run_git_at(&root, ["status", "--porcelain"])
                    .unwrap()
                    .is_empty()
            );
            assert!(
                run_git_at(&root, ["ls-tree", "HEAD", "README.md"])
                    .unwrap()
                    .is_empty()
            );
            if rename {
                assert_eq!(
                    run_git_at(&root, ["show", "HEAD:new.md"]).unwrap(),
                    "whole file\n"
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn selected_paths_commit_pathspec_magic_filename_does_not_broaden_staging() {
        let (_temp, root) = temp_git_repo();
        let magic = ":(glob)*.txt";
        fs::write(root.join(magic), "magic\n").unwrap();
        fs::write(root.join("other.txt"), "other\n").unwrap();
        enqueue_selected_paths_commit(&root, vec![magic.to_owned()]).unwrap();

        let report = QueueExecutor::new(
            root.clone(),
            selected_path_commit_adapters("Add magic filename"),
        )
        .drain()
        .await
        .unwrap();

        assert!(report.blocked.is_none(), "{report:?}");
        let committed =
            crate::git::run_git_at(&root, ["show", "--name-only", "--format=", "HEAD"]).unwrap();
        assert!(committed.lines().any(|line| line == magic), "{committed}");
        let status = crate::git::run_git_at(&root, ["status", "--porcelain"]).unwrap();
        assert!(status.contains("?? other.txt"), "{status}");
        assert!(!status.contains(magic), "{status}");
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn selected_paths_commit_runs_and_commits() {
        let (_temp, root) = temp_git_repo();
        fs::write(root.join("README.md"), "changed\n").unwrap();
        let id = enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Update readme",
                "body": "Test body"
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let queue = QueueStore::new(root.clone());
        queue.recover_interrupted().unwrap();
        let executor = QueueExecutor::new(root.clone(), adapters);
        let path = crate::runtime_config::tui_document::tui_config_path(&root);
        let stale = r#"{"workflow_overrides":{"ask":{"ask":{"harness":"claude"}}}}"#;
        fs::write(&path, stale).unwrap();
        let error = executor.drain().await.unwrap_err();
        assert!(format!("{error:#}").contains("workflow_overrides.ask.ask.harness"));
        assert_eq!(
            queue.read_item(id).unwrap().status,
            QueueItemStatus::Pending
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), stale);
        assert!(fake.requests().is_empty());
        fs::write(path, "{}").unwrap();
        executor.drain().await.unwrap();
        let log = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(log.trim(), "Update readme");
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].harness_role, Some(HarnessRole::Git));
        assert!(requests[0].timeout.is_zero());
        assert_eq!(requests[0].options.model.as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(requests[0].options.effort.as_deref(), Some("high"));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn git_commit_stage_all_stages_before_running_commit() {
        let (_temp, root) = temp_git_repo();
        fs::write(root.join("README.md"), "changed\n").unwrap();
        fs::write(root.join("new.txt"), "new\n").unwrap();
        enqueue_git_command_with_stage_all(
            &root,
            vec!["commit".to_owned(), "-m".to_owned(), "Stage all".to_owned()],
            false,
            true,
        )
        .unwrap();

        QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(subject.trim(), "Stage all");
        assert!(
            crate::git::run_git_at(&root, ["status", "--porcelain"])
                .unwrap()
                .trim()
                .is_empty()
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_uses_workflow_final_commit_message() {
        let (_temp, root) = temp_git_repo();
        let repo = GitRepo::require(&root).unwrap();
        let graph = WorkflowGraph::builder()
            .steps([
                Step::harness::<ImplementationResult>(
                    "implement",
                    HarnessKind::FakeCodex,
                    "implement",
                    Vec::new(),
                    StepMode::Mutating,
                    Duration::from_secs(1),
                    PermissionPosture::WorkspaceWrite,
                )
                .unwrap(),
                Step::tool::<RunTestsResult>(
                    "tests",
                    ToolSpec::RunTests { commands: vec![] },
                    vec!["implement".into()],
                    StepMode::ReadOnly,
                )
                .unwrap(),
                Step::git_tool(
                    "git",
                    "tests",
                    vec![],
                    "workflow.plan_implement_review.git",
                    vec!["implement".into(), "tests".into()],
                    Duration::from_secs(1),
                )
                .unwrap(),
            ])
            .final_step("git")
            .build()
            .unwrap();
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.clone(),
            Some(crate::workflows::types::WorkflowInput {
                user_prompt: "change readme".to_owned(),
                target: root.clone(),
                input: None,
                image_attachments: Vec::new(),
            }),
            TaskKind::Workflow,
            1,
        );
        metadata.status = TaskStatus::Completed;
        metadata.set_test_graph(graph.clone());
        let worktree = repo.create_worktree(metadata.id, "implement").unwrap();
        fs::write(worktree.join("README.md"), "workflow message\n").unwrap();
        let patch = GitRepo::diff_binary(&worktree).unwrap();
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let patch_rel = store.write_patch_artifacts("git", &patch).unwrap().unwrap();
        metadata.steps = graph
            .steps()
            .iter()
            .map(crate::artifacts::StepTaskMetadata::pending)
            .collect();
        metadata.step_mut("git").unwrap().patch = Some(patch_rel);
        store.replace_metadata(&metadata).unwrap();
        let git_schema = &graph.step("git").unwrap().output_schema;
        store
            .write_artifact(
                "git",
                &json!({
                    "subject": "Use workflow message",
                    "body": "From git artifact"
                }),
                git_schema,
            )
            .unwrap();
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        QueueStore::new(root.clone()).recover_interrupted().unwrap();
        QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(subject.trim(), "Use workflow message");
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_uses_recorded_workflow_commit_message_artifact() {
        let (_temp, root) = temp_git_repo();
        let repo = GitRepo::require(&root).unwrap();
        let graph = WorkflowGraph::builder()
            .steps([
                Step::harness::<ImplementationResult>(
                    "implement",
                    HarnessKind::FakeCodex,
                    "implement",
                    Vec::new(),
                    StepMode::Mutating,
                    Duration::from_secs(1),
                    PermissionPosture::WorkspaceWrite,
                )
                .unwrap(),
                Step::tool::<RunTestsResult>(
                    "tests",
                    ToolSpec::RunTests { commands: vec![] },
                    vec!["implement".into()],
                    StepMode::ReadOnly,
                )
                .unwrap(),
                Step::git_tool(
                    "git",
                    "tests",
                    vec![],
                    "workflow.plan_implement_review.git",
                    vec!["implement".into(), "tests".into()],
                    Duration::from_secs(1),
                )
                .unwrap(),
            ])
            .final_step("git")
            .build()
            .unwrap();
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.clone(),
            Some(crate::workflows::types::WorkflowInput {
                user_prompt: "change readme".to_owned(),
                target: root.clone(),
                input: None,
                image_attachments: Vec::new(),
            }),
            TaskKind::Workflow,
            1,
        );
        metadata.status = TaskStatus::Completed;
        metadata.set_test_graph(graph.clone());
        let worktree = repo.create_worktree(metadata.id, "implement").unwrap();
        fs::write(worktree.join("README.md"), "recorded artifact message\n").unwrap();
        let patch = GitRepo::diff_binary(&worktree).unwrap();
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let patch_rel = store.write_patch_artifacts("git", &patch).unwrap().unwrap();
        metadata.steps = graph
            .steps()
            .iter()
            .map(crate::artifacts::StepTaskMetadata::pending)
            .collect();
        metadata.step_mut("git").unwrap().patch = Some(patch_rel);
        let artifact_rel = "artifacts/git/attempt-01/output.json";
        let artifact_path = store.root().join(artifact_rel);
        write_json(
            &artifact_path,
            &json!({
                "subject": "Use recorded workflow message",
                "body": "From recorded artifact"
            }),
        )
        .unwrap();
        metadata.step_mut("git").unwrap().artifact = Some(artifact_rel.to_owned());
        store.replace_metadata(&metadata).unwrap();
        assert!(store.latest_execution("git").is_err());
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        QueueStore::new(root.clone()).recover_interrupted().unwrap();
        QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(subject.trim(), "Use recorded workflow message");
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_rehearses_tests_and_commit_message_in_pool_before_target_replay() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "rehearsed happy\n");
        let command = assert_target_clean_and_print_cwd_command(&root, "target-clean-check");
        write_queue_tests_config(&root, vec![command]);
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Apply rehearsed change",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 2);
        assert!(report.blocked.is_none());
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "rehearsed happy\n"
        );
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );

        let queue_store = QueueStore::new(root.clone());
        let item = queue_store
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        let rehearsal = item.task_delivery_rehearsal.expect("rehearsal metadata");
        let rehearsal_worktree = rehearsal
            .pooled_worktree_path
            .as_ref()
            .expect("rehearsal worktree");
        assert_ne!(rehearsal_worktree, &root);
        assert!(rehearsal_worktree.as_str().contains(".forgra"));
        assert!(rehearsal_worktree.as_str().contains("pool"));
        assert!(
            rehearsal
                .rehearsed_patch_path
                .as_ref()
                .is_some_and(|path| path.exists())
        );
        assert_pool_slot_idle(rehearsal_worktree);

        let logs = queue_store.read_logs(item.id).unwrap();
        assert!(logs.contains(rehearsal_worktree.as_str()));
        assert!(logs.contains("target-clean-check"));
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].step_id, "queue_commit_message");
        assert!(requests[0].prompt.contains("subject must agree"));
        assert!(requests[0].prompt.contains("README.md"));
        assert_eq!(&requests[0].cwd, rehearsal_worktree);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_nested_target_uses_mirrored_cwd_for_rehearsal_tests_and_agents() {
        let (_temp, root) = temp_git_repo();
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/README.md"), "base\n").unwrap();
        commit_all(&root, "add nested readme");
        let (store, mut metadata) =
            completed_task_delivery_path_fixture(&root, "pkg/README.md", "nested task\n");
        metadata.target = root.join("pkg");
        metadata.input = Some(WorkflowInput {
            user_prompt: "nested task".to_owned(),
            target: metadata.target.clone(),
            input: None,
            image_attachments: Vec::new(),
        });
        store.replace_metadata(&metadata).unwrap();
        let command = print_working_directory_command(&root, "nested-cwd-check");
        write_queue_tests_config(&root, vec![command]);
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Apply nested task",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        assert_eq!(
            fs::read_to_string(root.join("pkg/README.md")).unwrap(),
            "nested task\n"
        );
        let item = QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        let rehearsal_worktree = item
            .task_delivery_rehearsal
            .as_ref()
            .and_then(|rehearsal| rehearsal.pooled_worktree_path.as_ref())
            .expect("rehearsal worktree");
        let requests = fake.requests();
        assert_eq!(requests[0].step_id, "queue_commit_message");
        assert_eq!(requests[0].cwd, rehearsal_worktree.join("pkg"));
        let logs = QueueStore::new(root.clone()).read_logs(item.id).unwrap();
        let normalized_logs = logs.replace('\\', "/");
        assert!(normalized_logs.contains("/.forgra/worktrees/"));
        assert!(normalized_logs.contains("/pkg"));
    }

    #[tokio::test]
    async fn completed_queue_cleanup_releases_stale_owner_not_stored_path() {
        let (_temp, root) = temp_git_repo();
        let repo = GitRepo::require(&root).unwrap();
        let queue_store = QueueStore::new(root.clone());
        let task_id = Uuid::new_v4();
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        let resolver_step = queue_resolver_pool_step_id(item.id);
        let leaked_worktree = repo
            .acquire_pooled_worktree(task_id, &resolver_step)
            .unwrap();
        let reused_task_id = Uuid::new_v4();
        let reused_step = "different-owner";
        let reused_worktree = repo
            .acquire_pooled_worktree(reused_task_id, reused_step)
            .unwrap();
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some(repo.head_sha().unwrap()),
            attempt_count: 1,
            pooled_worktree_path: Some(reused_worktree.clone()),
            rehearsed_patch_path: None,
            failure_reason: None,
            target_head_ref: None,
            target_replay_started: false,
        });
        item.mark_finished(QueueItemStatus::Succeeded);
        queue_store.write_item(&item).unwrap();
        assert_pool_slot_leased_to(&leaked_worktree, task_id, &resolver_step);
        assert_pool_slot_leased_to(&reused_worktree, reused_task_id, reused_step);

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 0);
        assert!(report.blocked.is_none());
        assert_pool_slot_idle(&leaked_worktree);
        assert_pool_slot_leased_to(&reused_worktree, reused_task_id, reused_step);
        repo.release_pooled_worktree(&reused_worktree, reused_task_id, reused_step)
            .unwrap();
    }

    #[test]
    fn task_delivery_stale_target_head_retries_once_against_new_head() {
        let (_temp, root) = temp_git_repo();
        let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
        let task_id = Uuid::new_v4();
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some("old-head".to_owned()),
            attempt_count: 1,
            pooled_worktree_path: Some(root.join(".forgra/worktrees/pool/slot-1")),
            rehearsed_patch_path: None,
            failure_reason: None,
            target_head_ref: None,
            target_replay_started: false,
        });
        executor.store.write_item(&item).unwrap();
        let mut stale_retries = 0;
        let mut attempt_count = 1;

        executor
            .retry_or_block_stale_task_delivery(
                &mut item,
                &mut stale_retries,
                &mut attempt_count,
                "old-head".to_owned(),
                "new-head".to_owned(),
                "rehearsal",
            )
            .unwrap();

        assert_eq!(stale_retries, 1);
        assert_eq!(attempt_count, 2);
        assert!(item.task_delivery_rehearsal.is_none());
        assert_eq!(
            executor.store.read_logs(item.id).unwrap(),
            "target HEAD changed from old-head to new-head during rehearsal; retrying task delivery rehearsal\n"
        );
    }

    #[test]
    fn task_delivery_final_replay_stale_target_head_retries_once() {
        let (_temp, root) = temp_git_repo();
        let repo = GitRepo::require(&root).unwrap();
        let base_head = repo.head_sha().unwrap();
        crate::git::run_git_checked_at(
            &root,
            [
                "commit",
                "--allow-empty",
                "-m",
                "advance target before final replay",
            ],
        )
        .unwrap();
        let actual_head = repo.head_sha().unwrap();
        let task_id = Uuid::new_v4();
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        let patch_path = root.join(".forgra").join("unused.patch");
        fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        fs::write(&patch_path, "diff --git a/README.md b/README.md\n").unwrap();
        let rehearsal = TaskDeliveryRehearsal {
            base_head: base_head.clone(),
            worktree_path: root.clone(),
            rehearsed_patch_path: patch_path,
            commit_message: QueueCommitMessage {
                subject: "Apply after final replay retry".to_owned(),
                body: None,
            },
        };

        let outcome = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .apply_rehearsed_run_patch_to_target(&mut item, &repo, &rehearsal)
            .unwrap();

        assert!(matches!(
            outcome,
            TaskDeliveryTargetReplayOutcome::StaleTargetHead { expected, actual }
                if expected == base_head && actual == actual_head
        ));
        assert_eq!(item.phase, QueuePhase::CheckClean);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_recovers_already_applied_started_replay() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) = completed_workflow_apply_fixture(&root, "after stage lock retry\n");
        let (queue_store, item_id, _) = persist_dirty_started_replay_queue_item(
            &root,
            &store,
            &metadata,
            "Recover started replay",
            Some("Recovered body"),
        );
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);

        let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(retry_report.processed, 1);
        assert!(retry_report.blocked.is_none());
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
        let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(subject.trim(), "Recover started replay");
        let body = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%b"]).unwrap();
        assert!(body.contains("Recovered body"));
        let final_item = queue_store.read_item(item_id).unwrap();
        assert_eq!(final_item.status, QueueItemStatus::Succeeded);
        let logs = queue_store.read_logs(item_id).unwrap();
        assert!(logs.contains("recovered already-applied task delivery patch"));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_recovers_clean_post_commit_crash_without_replay() {
        let (_temp, root) = temp_git_repo();
        let repo = GitRepo::require(&root).unwrap();
        let base_head = repo.head_sha().unwrap();
        let (store, metadata) = completed_workflow_apply_fixture(&root, "post commit recovery\n");
        let patch_path = store
            .patch_path_for_step(&metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap();
        let (queue_store, item_id, rehearsed_patch_path) = persist_started_replay_queue_item(
            &root,
            metadata.id,
            &base_head,
            &patch_path,
            Some("Queued generated subject"),
            true,
        );

        let apply = GitRepo::apply_patch_clean_at(&root, &rehearsed_patch_path).unwrap();
        assert!(apply.success, "{}", apply.stderr);
        repo.stage_all().unwrap();
        repo.commit("Actual target subject", Some("Actual body"))
            .unwrap();
        let committed_head = repo.head_sha().unwrap();
        let committed_at = head_commit_time(&root);
        let committed_snapshot = status_and_index_snapshot(&root);
        assert!(repo.is_clean().unwrap());
        assert_eq!(store.read_metadata().unwrap().git_commit, None);

        assert_eq!(queue_store.recover_interrupted().unwrap(), 1);
        let retried = queue_store.retry_item(item_id).unwrap();
        assert_eq!(retried.status, QueueItemStatus::Pending);
        assert!(
            retried
                .task_delivery_rehearsal
                .as_ref()
                .is_some_and(|rehearsal| rehearsal.target_replay_started
                    && rehearsal.base_head.as_deref() == Some(base_head.as_str())
                    && rehearsal.rehearsed_patch_path.as_ref() == Some(&rehearsed_patch_path))
        );

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.blocked.is_none());
        assert_eq!(repo.head_sha().unwrap(), committed_head);
        assert_eq!(status_and_index_snapshot(&root), committed_snapshot);
        assert!(repo.is_clean().unwrap());
        let final_item = queue_store.read_item(item_id).unwrap();
        assert_eq!(final_item.status, QueueItemStatus::Succeeded);
        let delivered = store.read_metadata().unwrap();
        assert_eq!(delivered.status, TaskStatus::Completed);
        let git_commit = delivered.git_commit.expect("git commit metadata");
        assert_eq!(git_commit.sha, committed_head);
        assert_eq!(
            git_commit.subject.as_deref(),
            Some("Queued generated subject")
        );
        assert_eq!(git_commit.branch, None);
        assert_eq!(git_commit.committed_at, committed_at);
        assert_eq!(delivered.pull_request, None);
        let actual_subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(actual_subject.trim(), "Actual target subject");
        let logs = queue_store.read_logs(item_id).unwrap();
        assert!(logs.contains("recovered already-committed task delivery patch"));

        let mut dependent =
            TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        dependent.depends_on = vec![metadata.id];
        let evaluation = evaluate_task_dependencies(&root, &dependent);
        assert!(matches!(
            evaluation.dependencies[0].state,
            TaskDependencyState::Satisfied(ref detail) if detail == "committed to target"
        ));
        assert!(evaluation.is_satisfied());
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_recovery_blocks_clean_post_commit_mismatch_without_mutating_target() {
        enum Case {
            NonDirectChild,
            DiffMismatch,
        }

        for case in [Case::NonDirectChild, Case::DiffMismatch] {
            let (_temp, root) = temp_git_repo();
            let repo = GitRepo::require(&root).unwrap();
            let base_head = repo.head_sha().unwrap();
            let (store, metadata) = completed_workflow_apply_fixture(&root, "expected recovery\n");
            let patch_path = store
                .patch_path_for_step(&metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
                .unwrap();
            let (queue_store, item_id, _) = persist_started_replay_queue_item(
                &root,
                metadata.id,
                &base_head,
                &patch_path,
                Some("Should not recover mismatch"),
                false,
            );

            let expected_error = match case {
                Case::NonDirectChild => {
                    fs::write(root.join("README.md"), "first target advance\n").unwrap();
                    commit_all(&root, "first target advance");
                    fs::write(root.join("README.md"), "second target advance\n").unwrap();
                    commit_all(&root, "second target advance");
                    "does not match recorded base HEAD"
                }
                Case::DiffMismatch => {
                    fs::write(root.join("README.md"), "different direct child\n").unwrap();
                    commit_all(&root, "different direct child");
                    "differs from the committed target diff"
                }
            };
            let before_head = repo.head_sha().unwrap();
            let before_snapshot = status_and_index_snapshot(&root);
            assert!(repo.is_clean().unwrap());

            let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
                .drain()
                .await
                .unwrap();

            let blocked = report.blocked.expect("blocked queue item");
            assert_eq!(blocked.status, QueueItemStatus::Blocked);
            assert!(
                blocked
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains(expected_error)),
                "{blocked:?}"
            );
            assert_eq!(repo.head_sha().unwrap(), before_head);
            assert_eq!(status_and_index_snapshot(&root), before_snapshot);
            assert!(repo.is_clean().unwrap());
            assert_eq!(store.read_metadata().unwrap().git_commit, None);
            let final_item = queue_store.read_item(item_id).unwrap();
            assert_eq!(final_item.status, QueueItemStatus::Blocked);
            let logs = queue_store.read_logs(item_id).unwrap();
            assert!(logs.contains(expected_error));
        }
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_recovery_dirty_diff_mismatch_preserves_untracked_index_state() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) =
            completed_task_delivery_new_file_fixture(&root, "NEW.txt", "from task\n");
        let (queue_store, item_id, rehearsed_patch_path) = persist_dirty_started_replay_queue_item(
            &root,
            &store,
            &metadata,
            "Do not recover changed patch",
            None,
        );
        assert_eq!(
            fs::read_to_string(root.join("NEW.txt")).unwrap(),
            "from task\n"
        );
        let patch = fs::read_to_string(&rehearsed_patch_path).unwrap();
        let tampered_patch = tamper_new_file_patch_index_line(&patch);
        assert_ne!(tampered_patch, patch);
        fs::write(&rehearsed_patch_path, tampered_patch).unwrap();
        let reverse = run_git_raw_at(
            &root,
            [
                "apply",
                "--reverse",
                "--check",
                rehearsed_patch_path.as_str(),
            ],
        )
        .unwrap();
        assert!(reverse.success, "{}", reverse.stderr);

        let before_snapshot = status_and_index_snapshot(&root);
        assert!(before_snapshot.0.contains("?? NEW.txt"));
        assert!(before_snapshot.1.lines().any(|line| line == "NEW.txt"));

        let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let blocked_after_retry = retry_report.blocked.expect("blocked after retry");
        assert_eq!(blocked_after_retry.status, QueueItemStatus::Blocked);
        assert!(
            blocked_after_retry
                .error
                .as_deref()
                .is_some_and(|error| error.contains("preserved rehearsed patch differs"))
        );
        assert_eq!(status_and_index_snapshot(&root), before_snapshot);
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
        let final_item = queue_store.read_item(item_id).unwrap();
        assert_eq!(final_item.status, QueueItemStatus::Blocked);
        let logs = queue_store.read_logs(item_id).unwrap();
        assert!(logs.contains("preserved rehearsed patch differs from the dirty target diff"));
        assert!(!logs.contains("reverse patch validation failed"));
    }

    #[tokio::test]
    async fn truncated_preserved_rehearsed_patch_blocks_started_replay_recovery() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) =
            completed_task_delivery_new_file_fixture(&root, "NEW.txt", "from task\n");
        let (queue_store, item_id, rehearsed_patch_path) = persist_dirty_started_replay_queue_item(
            &root,
            &store,
            &metadata,
            "Do not commit truncated patch",
            None,
        );
        fs::write(&rehearsed_patch_path, "diff --git a/NEW.txt b/NEW.txt\n").unwrap();

        let before_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let before_snapshot = status_and_index_snapshot(&root);
        assert!(before_snapshot.0.contains("?? NEW.txt"));

        let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let blocked_after_retry = retry_report.blocked.expect("blocked after retry");
        assert_eq!(blocked_after_retry.status, QueueItemStatus::Blocked);
        assert!(
            blocked_after_retry.error.as_deref().is_some_and(
                |error| error.contains("preserved rehearsed patch failed reverse-check")
            )
        );
        assert_eq!(
            GitRepo::require(&root).unwrap().head_sha().unwrap(),
            before_head
        );
        assert_eq!(status_and_index_snapshot(&root), before_snapshot);
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);

        let final_item = queue_store.read_item(item_id).unwrap();
        let rehearsal = final_item
            .task_delivery_rehearsal
            .as_ref()
            .expect("rehearsal metadata");
        assert_eq!(rehearsal.attempt_count, 1);
        assert!(rehearsal.target_replay_started);
        let logs = queue_store.read_logs(item_id).unwrap();
        assert!(logs.contains("preserved rehearsed patch failed reverse-check"));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn remote_sync_rebase_conflict_ai_recovers_and_continues() {
        let (_temp, root) = temp_git_repo();
        configure_remote_with_conflicting_update(&root);
        commit_readme(&root, "local side\n", "local side");
        let store = QueueStore::new(root.clone());
        store.ensure().unwrap();
        enqueue_remote_sync(
            &store,
            "test remote sync".to_owned(),
            false,
            QueueItemSource::System {
                reason: "test".to_owned(),
            },
        )
        .unwrap();

        let question = |text: &str| HarnessUserQuestion {
            explain: None,
            kind: crate::harness_adapters::HarnessQuestionKind::CodexAppServerUserInput,
            question: text.to_owned(),
            options: vec![],
            restored_indices: Vec::new(),
        };
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![
                FakeAction::ask_user(crate::harness_adapters::HarnessQuestionBatch {
                    first: question("Keep the remote wording?"),
                    remaining: [question("Which title?")].into(),
                }),
                FakeAction::json_with_effects(
                    resolved_response("resolved remote rebase"),
                    [FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "resolved remote\n".to_owned(),
                    )],
                ),
            ],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let executor = QueueExecutor::new(root.clone(), adapters);
        let pause = executor
            .drain()
            .await
            .unwrap()
            .blocked
            .expect("paused resolver");
        let queue = QueueStore::new(root.clone());
        assert_eq!(
            queue.read_item(pause.id).unwrap().status,
            QueueItemStatus::WaitingForUser
        );
        let second = queue
            .answer_conflict_question(pause.id, "Keep the remote wording.")
            .unwrap();
        assert_eq!(second.status, QueueItemStatus::WaitingForUser);
        assert_eq!(second.phase, QueuePhase::WaitingForUser);
        assert_eq!(second.error.as_deref().unwrap().trim(), "Which title?");
        assert!(
            second
                .conflict_resolution
                .unwrap()
                .question_answer
                .is_none()
        );
        assert!(executor.drain().await.unwrap().blocked.is_some());
        assert_eq!(fake.requests().len(), 1);
        QueueStore::new(root.clone())
            .answer_conflict_question(pause.id, "Use the local title.")
            .unwrap();
        let report = executor.drain().await.unwrap();

        assert_eq!(report.processed, 1);
        assert!(report.blocked.is_none());
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "resolved remote\n"
        );
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );
        let item = store.list_items().unwrap().remove(0);
        assert!(item.ai_conflict_recovery_attempted);
        assert_eq!(item.status, QueueItemStatus::Succeeded);
        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].prompt.contains("Keep the remote wording."));
        assert!(requests[1].prompt.contains("Which title?"));
        assert!(requests[1].prompt.contains("Use the local title."));
        assert_eq!(requests[0].cwd, root);
        assert!(requests[0].prompt.contains("remote sync rebase"));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn queued_git_known_conflicts_ai_recover_and_continue() {
        let case = DirectGitConflictCase::Merge;
        let (_temp, root) = temp_git_repo();
        let args = prepare_direct_git_conflict(&root, case);
        enqueue_git_command(&root, args.clone(), false).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![
                FakeAction::ask_user(crate::harness_adapters::HarnessUserQuestion {
                    explain: None,
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    question: "Keep the remote wording?".into(),
                    options: vec![],
                    restored_indices: Vec::new(),
                }),
                FakeAction::json_with_effects(
                    resolved_response(case.label()),
                    [FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        format!("resolved {}\n", case.label()),
                    )],
                ),
            ],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let executor = QueueExecutor::new(root.clone(), adapters);
        let pause = executor
            .drain()
            .await
            .unwrap()
            .blocked
            .expect("paused resolver");
        let queue = QueueStore::new(root.clone());
        assert_eq!(
            queue.read_item(pause.id).unwrap().status,
            QueueItemStatus::WaitingForUser
        );
        queue
            .answer_conflict_question(pause.id, "Keep the remote wording.")
            .unwrap();
        let report = executor.drain().await.unwrap();

        if let Some(blocked) = report.blocked.as_ref() {
            let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
            panic!("{} blocked: {blocked:?}; item: {item:?}", case.label());
        }
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            format!("resolved {}\n", case.label())
        );
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );
        let git_item = QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| matches!(&item.kind, QueueItemKind::GitCommand { args: item_args, .. } if item_args == &args))
            .expect("git queue item");
        assert_eq!(git_item.status, QueueItemStatus::Succeeded);
        assert!(git_item.ai_conflict_recovery_attempted);
        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].prompt.contains("Keep the remote wording."));
        assert_eq!(requests[0].cwd, root);
        assert!(requests[0].prompt.contains(case.label()));
        assert!(requests[0].prompt.contains("## Objective"));
        assert!(requests[0].prompt.contains("## Context"));
        assert!(requests[0].prompt.contains("Source context:"));
        assert!(
            requests[0]
                .prompt
                .contains(&format!("git {}", args.join(" ")))
        );
        assert!(
            requests[0]
                .prompt
                .contains("Conflicted paths:\n- README.md")
        );
        assert!(requests[0].prompt.contains("Allowed edit paths:"));
        assert!(!requests[0].prompt.contains("Conflict diff:"));
        assert!(!requests[0].prompt.contains("diff --cc README.md"));
        assert!(!requests[0].prompt.contains("Task intent:"));
        assert!(!requests[0].prompt.contains("Implementation result:"));
        assert!(!requests[0].prompt.contains("Patch-touched paths:"));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn queued_git_does_not_continue_unrelated_manual_git_state_without_ai_attempt() {
        let (_temp, root) = temp_git_repo();
        let base_branch = current_branch(&root);
        crate::git::run_git_checked_at(&root, ["checkout", "-b", "clean-side"]).unwrap();
        fs::write(root.join("CLEAN.txt"), "clean side\n").unwrap();
        crate::git::run_git_checked_at(&root, ["add", "CLEAN.txt"]).unwrap();
        crate::git::run_git_checked_at(&root, ["commit", "-m", "clean side"]).unwrap();
        crate::git::run_git_checked_at(&root, ["checkout", base_branch.as_str()]).unwrap();
        let head_before_merge = GitRepo::require(&root).unwrap().head_sha().unwrap();
        crate::git::run_git_checked_at(&root, ["merge", "--no-commit", "--no-ff", "clean-side"])
            .unwrap();
        let repo = GitRepo::require(&root).unwrap();
        assert!(git_state_path_exists(&repo, "MERGE_HEAD").unwrap());

        let args = vec!["status".to_owned(), "--short".to_owned()];
        enqueue_git_command(&root, args.clone(), false).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        let repo = GitRepo::require(&root).unwrap();
        assert_eq!(repo.head_sha().unwrap(), head_before_merge);
        assert!(git_state_path_exists(&repo, "MERGE_HEAD").unwrap());
        let item = QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| matches!(&item.kind, QueueItemKind::GitCommand { args: item_args, .. } if item_args == &args))
            .expect("status queue item");
        assert_eq!(item.status, QueueItemStatus::Succeeded);
        assert!(!item.ai_conflict_recovery_attempted);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn direct_conflict_scope_allows_cleanly_applied_paths_from_operation() {
        let (_temp, root) = temp_git_repo();
        let base_branch = current_branch(&root);
        crate::git::run_git_checked_at(&root, ["checkout", "-b", "merge-side"]).unwrap();
        fs::write(root.join("README.md"), "merge side\n").unwrap();
        fs::write(root.join("CLEAN.txt"), "cleanly applied\n").unwrap();
        crate::git::run_git_checked_at(&root, ["add", "README.md", "CLEAN.txt"]).unwrap();
        crate::git::run_git_checked_at(&root, ["commit", "-m", "merge side"]).unwrap();
        crate::git::run_git_checked_at(&root, ["checkout", base_branch.as_str()]).unwrap();
        commit_readme(&root, "target side\n", "target side");
        let args = vec!["merge".to_owned(), "merge-side".to_owned()];
        enqueue_git_command(&root, args.clone(), false).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("resolved merge with clean path"),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved merge\n".to_owned(),
                )],
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "resolved merge\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("CLEAN.txt")).unwrap(),
            "cleanly applied\n"
        );
        let git_item = QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| matches!(&item.kind, QueueItemKind::GitCommand { args: item_args, .. } if item_args == &args))
            .expect("merge queue item");
        assert_eq!(git_item.status, QueueItemStatus::Succeeded);
        assert!(git_item.ai_conflict_recovery_attempted);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn direct_conflict_scope_rejects_cleanly_applied_path_mutation() {
        let (_temp, root) = temp_git_repo();
        let base_branch = current_branch(&root);
        crate::git::run_git_checked_at(&root, ["checkout", "-b", "merge-side"]).unwrap();
        fs::write(root.join("README.md"), "merge side\n").unwrap();
        fs::write(root.join("CLEAN.txt"), "cleanly applied\n").unwrap();
        crate::git::run_git_checked_at(&root, ["add", "README.md", "CLEAN.txt"]).unwrap();
        crate::git::run_git_checked_at(&root, ["commit", "-m", "merge side"]).unwrap();
        crate::git::run_git_checked_at(&root, ["checkout", base_branch.as_str()]).unwrap();
        commit_readme(&root, "target side\n", "target side");
        let args = vec!["merge".to_owned(), "merge-side".to_owned()];
        enqueue_git_command(&root, args, false).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("resolved merge with clean path mutation"),
                [
                    FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "resolved merge\n".to_owned(),
                    ),
                    FakeEffect::write_file_and_stage(
                        "CLEAN.txt".to_owned(),
                        "resolver changed clean path\n".to_owned(),
                    ),
                ],
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Conflict);
        assert_eq!(
            blocked.error.as_deref(),
            Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
        );
        let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
        assert!(
            item.conflict_resolution
                .as_ref()
                .and_then(|metadata| metadata.failure_reason.as_deref())
                .is_some_and(|failure| failure.contains("CLEAN.txt"))
        );
        assert_eq!(
            fs::read_to_string(root.join("CLEAN.txt")).unwrap(),
            "resolver changed clean path\n"
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn direct_conflict_scope_rejects_preexisting_dirty_path_mutation() {
        let (_temp, root) = temp_git_repo();
        fs::write(root.join("DIRTY.txt"), "original dirty file\n").unwrap();
        commit_all(&root, "add dirty file");
        let args = prepare_direct_git_conflict(&root, DirectGitConflictCase::Merge);
        fs::write(root.join("DIRTY.txt"), "preexisting dirty\n").unwrap();
        enqueue_git_command(&root, args, false).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("resolved merge with dirty path mutation"),
                [
                    FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "resolved merge\n".to_owned(),
                    ),
                    FakeEffect::write_file_and_stage(
                        "DIRTY.txt".to_owned(),
                        "resolver changed dirty path\n".to_owned(),
                    ),
                ],
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Conflict);
        assert_eq!(
            blocked.error.as_deref(),
            Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
        );
        let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
        assert!(
            item.conflict_resolution
                .as_ref()
                .and_then(|metadata| metadata.failure_reason.as_deref())
                .is_some_and(|failure| failure.contains("DIRTY.txt"))
        );
        assert_eq!(
            fs::read_to_string(root.join("DIRTY.txt")).unwrap(),
            "resolver changed dirty path\n"
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn queued_git_apply_three_way_recovery_completes_staged_without_continue() {
        let (_temp, root) = temp_git_repo();
        let patch_path =
            prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
        let args = vec![
            "apply".to_owned(),
            "--3way".to_owned(),
            patch_path.to_string(),
        ];
        enqueue_git_command(&root, args.clone(), false).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("resolved apply"),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved apply\n".to_owned(),
                )],
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        assert_eq!(report.processed, 2);
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "resolved apply\n"
        );
        assert_eq!(
            staged_files(&GitRepo::require(&root).unwrap()).unwrap(),
            vec!["README.md".to_owned()]
        );
        let item = QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| matches!(&item.kind, QueueItemKind::GitCommand { args: item_args, .. } if item_args == &args))
            .expect("apply queue item");
        assert_eq!(item.status, QueueItemStatus::Succeeded);
        assert!(item.ai_conflict_recovery_attempted);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn queued_git_apply_three_way_recovery_requires_staged_original_conflict_path() {
        let (_temp, root) = temp_git_repo();
        let patch_path =
            prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
        let args = vec![
            "apply".to_owned(),
            "--3way".to_owned(),
            patch_path.to_string(),
        ];
        enqueue_git_command(&root, args, false).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("reset without staged resolution"),
                [FakeEffect::run_git(vec![
                    "reset".to_owned(),
                    "--hard".to_owned(),
                    "HEAD".to_owned(),
                ])],
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Conflict);
        assert_eq!(
            blocked.error.as_deref(),
            Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
        );
        let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
        assert_eq!(
            item.ai_conflict_recovery_conflicted_paths,
            vec!["README.md".to_owned()]
        );
        assert!(
            item.conflict_resolution
                .as_ref()
                .and_then(|metadata| metadata.failure_reason.as_deref())
                .is_some_and(|failure| failure.contains("requires staged resolutions"))
        );
        assert!(
            GitRepo::require(&root)
                .unwrap()
                .conflicted_paths()
                .unwrap()
                .is_empty()
        );
        assert!(
            staged_files(&GitRepo::require(&root).unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn direct_conflict_recovery_failure_preserves_conflict_state() {
        let (_temp, root) = temp_git_repo();
        let patch_path =
            prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
        let args = vec![
            "apply".to_owned(),
            "--3way".to_owned(),
            patch_path.to_string(),
        ];
        enqueue_git_command(&root, args, false).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json(resolved_response("claimed resolved"))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Conflict);
        assert_eq!(
            blocked.error.as_deref(),
            Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
        );
        let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
        assert!(item.ai_conflict_recovery_attempted);
        assert_eq!(fake.requests().len(), 1);
        assert!(
            item.conflict_resolution
                .as_ref()
                .and_then(|metadata| metadata.failure_reason.as_deref())
                .is_some()
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn direct_conflict_answer_requires_the_saved_merge_head() {
        let (_temp, root) = temp_git_repo();
        let args = prepare_direct_git_conflict(&root, DirectGitConflictCase::Merge);
        let queued = enqueue_git_command(&root, args.clone(), false).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::ask_user(
                crate::harness_adapters::HarnessUserQuestion {
                    explain: None,
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    question: "Which wording?".into(),
                    options: vec![],
                    restored_indices: Vec::new(),
                },
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());
        let executor = QueueExecutor::new(root.clone(), adapters);
        let report = executor.drain().await.unwrap();
        assert_eq!(
            report.blocked.unwrap().status,
            QueueItemStatus::WaitingForUser
        );
        let mut item = executor
            .store
            .answer_conflict_question(queued, "Keep target wording")
            .unwrap();
        let repo = GitRepo::require(&root).unwrap();
        let saved = item
            .conflict_resolution
            .as_mut()
            .unwrap()
            .direct_target
            .as_mut()
            .unwrap();
        assert_eq!(
            saved.identity,
            DirectConflictOperation::Merge.identity(&repo).unwrap()
        );
        saved.identity = Some("other paused merge".into());
        let error = executor
            .try_continue_existing_direct_target_resolution(&mut item, &repo, Some(&args))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no longer matches"));
        assert_eq!(fake.requests().len(), 1);
        assert!(!repo.conflicted_paths().unwrap().is_empty());
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn direct_conflict_continue_failure_blocks_for_manual_retry() {
        let (_temp, root) = temp_git_repo();
        let args = prepare_direct_git_conflict(&root, DirectGitConflictCase::Merge);
        enqueue_git_command(&root, args, false).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("resolved then locked"),
                [
                    FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "resolved then lock\n".to_owned(),
                    ),
                    FakeEffect::lock_git_index(),
                ],
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Conflict);
        assert_eq!(
            blocked.error.as_deref(),
            Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
        );
        let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
        assert!(
            item.conflict_resolution
                .as_ref()
                .and_then(|metadata| metadata.failure_reason.as_deref())
                .is_some_and(|failure| failure.contains("--continue failed"))
        );
        remove_file_if_exists(git_index_lock_path(&root)).unwrap();
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn direct_conflict_retry_continues_manual_resolution_without_ai() {
        let (_temp, root) = temp_git_repo();
        let patch_path =
            prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
        let args = vec![
            "apply".to_owned(),
            "--3way".to_owned(),
            patch_path.to_string(),
        ];
        enqueue_git_command(&root, args, false).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::fail("resolver unavailable".to_owned())],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());
        let first_report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();
        let blocked = first_report.blocked.expect("blocked queue item");

        fs::write(root.join("README.md"), "manual resolution\n").unwrap();
        crate::git::run_git_checked_at(&root, ["add", "--", "README.md"]).unwrap();
        let queue_store = QueueStore::new(root.clone());
        let retried = queue_store.retry_item(blocked.id).unwrap();
        assert!(retried.ai_conflict_recovery_attempted);

        let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert!(retry_report.blocked.is_none());
        assert_eq!(fake.requests().len(), 1);
        let item = queue_store.read_item(blocked.id).unwrap();
        assert_eq!(item.status, QueueItemStatus::Succeeded);
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "manual resolution\n"
        );
        assert_eq!(
            staged_files(&GitRepo::require(&root).unwrap()).unwrap(),
            vec!["README.md".to_owned()]
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_retry_after_failed_ai_recovery_does_not_invoke_ai_again() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "run side\n");
        fs::write(root.join("README.md"), "target side\n").unwrap();
        commit_all(&root, "advance target");
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let first_fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json(resolved_response("claimed resolved"))],
        )]));
        let mut first_adapters = HarnessAdapterMap::new();
        first_adapters.insert(HarnessKind::Codex, first_fake.clone());
        let first_report = QueueExecutor::new(root.clone(), first_adapters)
            .drain()
            .await
            .unwrap();
        let blocked = first_report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Conflict);
        assert_eq!(first_fake.requests().len(), 1);

        let queue_store = QueueStore::new(root.clone());
        let retried = queue_store.retry_item(blocked.id).unwrap();
        assert!(retried.ai_conflict_recovery_attempted);
        let second_fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("would resolve"),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "would resolve\n".to_owned(),
                )],
            )],
        )]));
        let mut second_adapters = HarnessAdapterMap::new();
        second_adapters.insert(HarnessKind::Codex, second_fake.clone());
        let second_report = QueueExecutor::new(root.clone(), second_adapters)
            .drain()
            .await
            .unwrap();

        let blocked_again = second_report.blocked.expect("blocked after retry");
        assert_eq!(blocked_again.status, QueueItemStatus::Conflict);
        assert!(second_fake.requests().is_empty());
        let item = queue_store.read_item(blocked.id).unwrap();
        assert!(item.ai_conflict_recovery_attempted);
        assert_eq!(item.status, QueueItemStatus::Conflict);
        assert_eq!(
            item.error.as_deref(),
            Some(AI_CONFLICT_RECOVERY_FAILED_ERROR)
        );
        assert!(
            item.conflict_resolution
                .as_ref()
                .and_then(|metadata| metadata.pooled_worktree_path.as_ref())
                .is_some()
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn queue_commit_recovery_skips_commit_message_when_continue_already_committed() {
        let (_temp, root) = temp_git_repo();
        let args = prepare_direct_git_conflict(&root, DirectGitConflictCase::Merge);
        enqueue_git_command(&root, args, true).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                resolved_response("resolved merge commit"),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved merge commit\n".to_owned(),
                )],
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );
        assert_eq!(
            fake.requests()
                .iter()
                .filter(|request| request.step_id == "queue_commit_message")
                .count(),
            0
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn queue_commit_recovery_commits_staged_apply_three_way_resolution() {
        let (_temp, root) = temp_git_repo();
        let patch_path =
            prepare_apply_three_way_conflict_patch(&root, "apply side\n", "target side\n");
        let args = vec![
            "apply".to_owned(),
            "--3way".to_owned(),
            patch_path.to_string(),
        ];
        enqueue_git_command(&root, args, true).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "queue_conflict_resolution".to_owned(),
                vec![FakeAction::json_with_effects(
                    resolved_response("resolved queue commit"),
                    [FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "resolved queue commit\n".to_owned(),
                    )],
                )],
            ),
            (
                "queue_commit_message".to_owned(),
                vec![FakeAction::json(json!({
                    "subject": "Commit recovered apply",
                    "body": null
                }))],
            ),
        ]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());
        let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(subject.trim(), "Commit recovered apply");
        assert_eq!(
            fake.requests()
                .iter()
                .filter(|request| request.step_id == "queue_commit_message")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn task_delivery_recovery_refuses_extra_dirty_paths() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) = completed_task_delivery_fixture(&root, "patch plus extra path\n");
        let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let (queue_store, item_id, _) = persist_dirty_started_replay_queue_item(
            &root,
            &store,
            &metadata,
            "Should not recover extra",
            None,
        );
        fs::write(root.join("UNRELATED.txt"), "extra\n").unwrap();

        let retry_report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let blocked_after_retry = retry_report.blocked.expect("blocked after retry");
        assert_eq!(blocked_after_retry.status, QueueItemStatus::Blocked);
        assert!(
            blocked_after_retry
                .error
                .as_deref()
                .is_some_and(|error| error.contains("dirty paths outside patch scope"))
        );
        let repo = GitRepo::require(&root).unwrap();
        assert_eq!(repo.head_sha().unwrap(), initial_head);
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
        assert!(!repo.is_clean().unwrap());
        let logs = queue_store.read_logs(item_id).unwrap();
        assert!(logs.contains("dirty paths outside patch scope: UNRELATED.txt"));
    }

    #[tokio::test]
    async fn task_delivery_recovery_ignores_dirty_target_without_started_replay() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) = completed_task_delivery_fixture(&root, "manually applied\n");
        let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let item_id =
            enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
                .unwrap();
        let queue_store = QueueStore::new(root.clone());
        for mut item in queue_store.list_items().unwrap() {
            if matches!(item.kind, QueueItemKind::RemoteSync { .. }) {
                item.mark_finished(QueueItemStatus::Succeeded);
                queue_store.write_item(&item).unwrap();
            }
        }
        let patch_path = store
            .patch_path_for_step(&metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap();
        let apply = GitRepo::apply_patch_clean_at(&root, &patch_path).unwrap();
        assert!(apply.success);

        let mut item = queue_store.read_item(item_id).unwrap();
        item.generated_commit_message = Some(QueueCommitMessage {
            subject: "Do not recover manual patch".to_owned(),
            body: None,
        });
        queue_store.write_item(&item).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("uncommitted changes"))
        );
        let repo = GitRepo::require(&root).unwrap();
        assert_eq!(repo.head_sha().unwrap(), initial_head);
        assert!(!repo.is_clean().unwrap());
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
        let final_item = queue_store.read_item(item_id).unwrap();
        assert_eq!(final_item.status, QueueItemStatus::Blocked);
        assert!(final_item.task_delivery_rehearsal.is_none());
        let logs = queue_store.read_logs(item_id).unwrap();
        assert!(!logs.contains("recovered already-applied task delivery patch"));
    }

    #[test]
    fn task_delivery_repeated_stale_target_head_blocks_after_retry() {
        let (_temp, root) = temp_git_repo();
        let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
        let task_id = Uuid::new_v4();
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some("old".to_owned()),
            attempt_count: 1,
            pooled_worktree_path: Some(root.join(".forgra/worktrees/pool/slot-1")),
            rehearsed_patch_path: None,
            failure_reason: None,
            target_head_ref: None,
            target_replay_started: false,
        });
        executor.store.write_item(&item).unwrap();
        let mut stale_retries = 0;
        let mut attempt_count = 1;

        executor
            .retry_or_block_stale_task_delivery(
                &mut item,
                &mut stale_retries,
                &mut attempt_count,
                "old".to_owned(),
                "new".to_owned(),
                "rehearsal",
            )
            .unwrap();
        assert_eq!(stale_retries, 1);
        assert_eq!(attempt_count, 2);
        assert_eq!(item.status, QueueItemStatus::Pending);
        assert!(item.task_delivery_rehearsal.is_none());
        assert!(
            executor
                .store
                .read_logs(item.id)
                .unwrap()
                .contains("retrying task delivery rehearsal")
        );
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some("new".to_owned()),
            attempt_count: 2,
            pooled_worktree_path: Some(root.join(".forgra/worktrees/pool/slot-1")),
            rehearsed_patch_path: None,
            failure_reason: None,
            target_head_ref: None,
            target_replay_started: false,
        });

        let error = executor
            .retry_or_block_stale_task_delivery(
                &mut item,
                &mut stale_retries,
                &mut attempt_count,
                "new".to_owned(),
                "newer".to_owned(),
                "final target replay",
            )
            .unwrap_err();
        assert!(format!("{error:#}").contains("retry limit exceeded"));
        assert_eq!(item.status, QueueItemStatus::Blocked);
        assert!(
            item.error
                .as_deref()
                .is_some_and(|error| error.contains("retry limit exceeded"))
        );
        assert_eq!(
            item.task_delivery_rehearsal
                .as_ref()
                .and_then(|rehearsal| rehearsal.failure_reason.as_deref()),
            Some("target HEAD changed from new to newer during final target replay")
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_in_scope_queue_test_mutation_is_included_in_rehearsed_patch() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "before check mutation\n");
        let command = mutate_rehearsal_file_command(
            &root,
            "mutate-readme-check",
            "README.md",
            "after check mutation\n",
        );
        write_queue_tests_config(&root, vec![command]);
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Include queue test mutation",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        let readme = fs::read_to_string(root.join("README.md"))
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(readme, "after check mutation\n");

        let queue_store = QueueStore::new(root.clone());
        let item = queue_store
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        let patch_path = item
            .task_delivery_rehearsal
            .as_ref()
            .and_then(|rehearsal| rehearsal.rehearsed_patch_path.as_ref())
            .expect("rehearsed patch");
        let patch = fs::read_to_string(patch_path).unwrap();
        assert!(patch.contains("after check mutation"));
    }

    #[test]
    fn task_delivery_in_scope_unusual_path_queue_test_mutation_passes_scope_validation() {
        let (_temp, root) = temp_git_repo();
        let path = "dir/a b/file name.txt";
        let patch = fast_new_file_patch(&root, path, "after check mutation\n");
        let touched_paths = GitRepo::patch_touched_paths_from_text(&patch);
        assert!(touched_paths.contains(path));

        fs::create_dir_all(root.join("dir/a b")).unwrap();
        fs::write(root.join(path), "after check mutation\n").unwrap();
        GitRepo::validate_changed_paths_in_scope(&root, &touched_paths).unwrap();
        fs::write(root.join("outside.txt"), "outside patch").unwrap();
        let error = GitRepo::validate_changed_paths_in_scope(&root, &touched_paths).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("outside original patch scope: outside.txt")
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_out_of_scope_queue_test_mutation_blocks_before_target_apply() {
        let (_temp, root) = temp_git_repo();
        let initial_readme = fs::read_to_string(root.join("README.md")).unwrap();
        let (_store, metadata) =
            completed_task_delivery_fixture(&root, "before outside mutation\n");
        let command = mutate_rehearsal_file_command(
            &root,
            "mutate-out-of-scope-check",
            "OUT_OF_SCOPE.txt",
            "outside\n",
        );
        write_queue_tests_config(&root, vec![command]);
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Should not be used",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("OUT_OF_SCOPE.txt"))
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            initial_readme
        );
        assert!(!root.join("OUT_OF_SCOPE.txt").exists());
        assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());

        let item = QueueStore::new(root.clone()).read_item(blocked.id).unwrap();
        let rehearsal = item.task_delivery_rehearsal.expect("rehearsal metadata");
        assert!(rehearsal.rehearsed_patch_path.is_none());
        assert!(
            rehearsal
                .failure_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("OUT_OF_SCOPE.txt"))
        );
        assert!(item.conflict_resolution.is_none());
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_queue_test_failure_reworks_run_and_unblocks_later_items() {
        let (_temp, root) = temp_git_repo();
        let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let initial_readme = fs::read_to_string(root.join("README.md")).unwrap();
        let (store, mut metadata) = completed_workflow_apply_fixture(&root, "queue test change\n");
        let submitted = fs::read(store.final_patch_path()).unwrap();
        let runtime_options = crate::task_options::TaskOptions::default()
            .with_labels(["preserved-runtime-option".to_owned()])
            .with_automation(crate::workflows::types::TaskAutomationMode::Automatic);
        metadata.runtime_options = Some(runtime_options.clone());
        store.replace_metadata(&metadata).unwrap();
        let serial_predecessor = Uuid::new_v4();
        let existing_manifest = crate::launch_manifest::TuiLaunchManifest::start_workflow(
            metadata.workflow_id.clone(),
            WorkflowInput {
                user_prompt: "original launch".to_owned(),
                target: root.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            metadata.jobs,
            crate::task_options::TaskOptions::default(),
        )
        .with_serial_predecessors([serial_predecessor]);
        crate::launch_manifest::write_tui_launch_manifest(store.root(), &existing_manifest)
            .unwrap();
        fs::create_dir_all(root.join(".forgra")).unwrap();
        fs::write(
            root.join(".forgra").join("config.json"),
            serde_json::to_string_pretty(&json!({
                "queue": {
                    "tests": [
                        ["git", "diff", format!("--output={}", store.final_patch_path()), "--", "absent.txt"],
                        ["git", "diff", "--cached", "--exit-code", "--", "README.md"]
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
        enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.reworked_task_ids, vec![metadata.id]);
        assert_eq!(report.processed, 3);
        assert!(report.blocked.is_none());
        let repo = GitRepo::require(&root).unwrap();
        assert_eq!(repo.head_sha().unwrap(), initial_head);
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            initial_readme
        );
        assert!(repo.is_clean().unwrap());
        let queue_store = QueueStore::new(root.clone());
        let items = queue_store.list_items().unwrap();
        let apply_item = items
            .iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        assert!(
            !queue_store
                .read_logs(apply_item.id)
                .unwrap()
                .contains("resetting target")
        );

        assert_eq!(apply_item.status, QueueItemStatus::Reworked);
        assert_eq!(apply_item.phase, QueuePhase::Completed);
        assert!(
            apply_item
                .error
                .as_deref()
                .is_some_and(|error| error.contains("queued for rework"))
        );
        let git_item = items
            .iter()
            .find(|item| {
                matches!(
                    &item.kind,
                    QueueItemKind::GitCommand { args, .. } if args == &vec!["status".to_owned()]
                )
            })
            .expect("later git item");
        assert_eq!(git_item.status, QueueItemStatus::Succeeded);

        let reworked = store.read_metadata().unwrap();
        assert!(fs::read(store.final_patch_path()).unwrap().is_empty());
        let source = reworked
            .step("implement")
            .unwrap()
            .retry_state
            .delivery_rework_execution
            .unwrap();
        assert_eq!(
            fs::read(
                store
                    .execution(source)
                    .unwrap()
                    .delivery_rework_patch_path()
            )
            .unwrap(),
            submitted
        );
        assert_eq!(reworked.status, TaskStatus::Queued);
        let launch_manifest =
            crate::launch_manifest::read_tui_launch_manifest(store.root()).unwrap();
        assert_eq!(launch_manifest.workflow_options(), Some(&runtime_options));
        assert_eq!(launch_manifest.serial_predecessors(), [serial_predecessor]);
        assert!(matches!(
            launch_manifest.operation,
            crate::launch_manifest::TuiLaunchOperation::Resume { .. }
        ));
        for step_id in ["implement", "tests", "git"] {
            let step = reworked.step(step_id).unwrap();
            assert_eq!(step.status, crate::artifacts::StepStatus::Pending);
            assert!(step.artifact.is_none());
            assert!(step.patch.is_none());
        }

        let test_rework = store
            .latest_test_rework("implement")
            .unwrap()
            .expect("test rework");
        assert_eq!(test_rework.tests_step, "tests");
        assert_eq!(test_rework.implement_step, "implement");
        assert!(!test_rework.automatic);
        let tests: RunTestsResult = serde_json::from_value(test_rework.tests.clone()).unwrap();
        assert!(!tests.passed);
        assert_eq!(
            tests.commands[1].command,
            vec!["git", "diff", "--cached", "--exit-code", "--", "README.md"]
        );
        assert!(tests.commands[1].stdout.contains("queue test change"));
        assert!(test_rework.feedback.is_empty());
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_missing_nextest_queue_test_blocks_without_rework() {
        let (_temp, root) = temp_git_repo();
        let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let initial_readme = fs::read_to_string(root.join("README.md")).unwrap();
        let (store, metadata) = completed_workflow_apply_fixture(&root, "queue test change\n");
        let command = write_queue_test_script(
            &root,
            "missing-nextest-check",
            "echo error: no such command: `nextest` 1>&2\r\nexit /b 101".to_owned(),
            "echo 'error: no such command: `nextest`' >&2\nexit 101".to_owned(),
        );
        write_queue_tests_config(&root, vec![command]);
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
        enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert!(report.reworked_task_ids.is_empty());
        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("infrastructure/tooling"))
        );
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("nextest"))
        );

        let repo = GitRepo::require(&root).unwrap();
        assert_eq!(repo.head_sha().unwrap(), initial_head);
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            initial_readme
        );
        assert!(repo.is_clean().unwrap());
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
        assert!(store.test_reworks_for_step("tests").unwrap().is_empty());

        let queue_store = QueueStore::new(root.clone());
        let items = queue_store.list_items().unwrap();
        let apply_item = items
            .iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        assert_eq!(apply_item.status, QueueItemStatus::Blocked);
        assert!(
            apply_item
                .error
                .as_deref()
                .is_some_and(|error| error.contains("nextest"))
        );
        let git_item = items
            .iter()
            .find(|item| {
                matches!(
                    &item.kind,
                    QueueItemKind::GitCommand { args, .. } if args == &vec!["status".to_owned()]
                )
            })
            .expect("later git item");
        assert_eq!(git_item.status, QueueItemStatus::Pending);

        let logs = queue_store.read_logs(apply_item.id).unwrap();
        assert!(logs.contains("target was not changed"));
        assert!(!logs.contains("queued for rework"));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_queue_test_artifacts_redact_command_stdout_stderr() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) = completed_workflow_apply_fixture(&root, "queue secret check\n");
        let mut command = write_queue_test_script(
            &root,
            "secret-failing-check",
            "echo stdout GITHUB_TOKEN=queue-secret-value\r\necho stderr Authorization: Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ== 1>&2\r\nexit /b 1".to_owned(),
            "echo 'stdout GITHUB_TOKEN=queue-secret-value'\necho 'stderr Authorization: Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==' >&2\nexit 1".to_owned(),
        );
        command.push("--api-key=plain-secret-value".to_owned());
        write_queue_tests_config(&root, vec![command]);
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert_eq!(report.reworked_task_ids, vec![metadata.id]);
        let test_rework = store
            .latest_test_rework("implement")
            .unwrap()
            .expect("test rework");
        let tests: RunTestsResult = serde_json::from_value(test_rework.tests.clone()).unwrap();
        let result = &tests.commands[0];
        assert!(
            result
                .command
                .iter()
                .any(|arg| arg == "--api-key=[REDACTED]")
        );
        assert!(result.stdout.contains("GITHUB_TOKEN=[REDACTED]"));
        assert!(result.stderr.contains("Authorization: Basic [REDACTED]"));
        let persisted_tests = serde_json::to_string(&test_rework.tests).unwrap();
        for secret in [
            "plain-secret-value",
            "queue-secret-value",
            "QWxhZGRpbjpvcGVuIHNlc2FtZQ==",
        ] {
            assert!(!persisted_tests.contains(secret), "{persisted_tests}");
        }

        let queue_store = QueueStore::new(root.clone());
        let apply_item = queue_store
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        let logs = queue_store.read_logs(apply_item.id).unwrap();
        assert!(logs.contains("--api-key=[REDACTED]"));
        assert!(logs.contains("GITHUB_TOKEN=[REDACTED]"));
        assert!(logs.contains("Authorization: Basic [REDACTED]"));
        assert!(!logs.contains("plain-secret-value"), "{logs}");
        assert!(!logs.contains("queue-secret-value"), "{logs}");
        assert!(!logs.contains("QWxhZGRpbjpvcGVuIHNlc2FtZQ=="), "{logs}");
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_queue_test_failure_stops_after_rework_when_requested() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) = completed_workflow_apply_fixture(&root, "queue test change\n");
        write_queue_tests_config(
            &root,
            vec![vec![
                "git".to_owned(),
                "diff".to_owned(),
                "--cached".to_owned(),
                "--exit-code".to_owned(),
                "--".to_owned(),
                "README.md".to_owned(),
            ]],
        );
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
        enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .with_options(QueueExecutorOptions {
                stop_after_rework: true,
                ..QueueExecutorOptions::default()
            })
            .drain()
            .await
            .unwrap();

        assert_eq!(report.reworked_task_ids, vec![metadata.id]);
        assert_eq!(report.processed, 2);
        assert!(report.blocked.is_none());

        let items = QueueStore::new(root).list_items().unwrap();
        let apply_item = items
            .iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        assert_eq!(apply_item.status, QueueItemStatus::Reworked);

        let git_item = items
            .iter()
            .find(|item| {
                matches!(
                    &item.kind,
                    QueueItemKind::GitCommand { args, .. } if args == &vec!["status".to_owned()]
                )
            })
            .expect("later git item");
        assert_eq!(git_item.status, QueueItemStatus::Pending);
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_failed_queue_test_target_mutation_blocks_queue() {
        let (_temp, root) = temp_git_repo();
        let initial_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let (store, metadata) = completed_workflow_apply_fixture(&root, "queue test change\n");
        let command = mutate_target_readme_and_fail_command(
            &root,
            "mutate-target-and-fail-check",
            "target check mutation",
        );
        write_queue_tests_config(&root, vec![command]);
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
        enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        assert!(report.reworked_task_ids.is_empty());
        assert_eq!(report.processed, 2);
        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("uncommitted changes"))
        );

        let repo = GitRepo::require(&root).unwrap();
        assert_eq!(repo.head_sha().unwrap(), initial_head);
        assert!(!repo.is_clean().unwrap());
        assert_eq!(
            fs::read_to_string(root.join("README.md"))
                .unwrap()
                .replace("\r\n", "\n"),
            "target check mutation\n"
        );

        let queue_store = QueueStore::new(root.clone());
        let items = queue_store.list_items().unwrap();
        let apply_item = items
            .iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        assert_eq!(apply_item.status, QueueItemStatus::Blocked);
        assert!(
            apply_item
                .task_delivery_rehearsal
                .as_ref()
                .and_then(|rehearsal| rehearsal.failure_reason.as_deref())
                .is_some_and(|reason| reason.contains("uncommitted changes"))
        );
        let git_item = items
            .iter()
            .find(|item| {
                matches!(
                    &item.kind,
                    QueueItemKind::GitCommand { args, .. } if args == &vec!["status".to_owned()]
                )
            })
            .expect("later git item");
        assert_eq!(git_item.status, QueueItemStatus::Pending);
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
    }

    #[test]
    fn queue_test_failure_classifies_missing_nextest_as_infrastructure() {
        let tests = failed_queue_tests(
            vec!["cargo", "nextest", "run"],
            Some(101),
            "",
            "error: no such command: `nextest`\n\nhelp: a command with a similar name exists: `test`",
        );

        match classify_queue_test_failure(&tests) {
            Some(QueueTestFailureClassification::Infrastructure { reason }) => {
                assert!(reason.contains("nextest"), "{reason}");
            }
            other => panic!("expected infrastructure classification, got {other:?}"),
        }
    }

    #[test]
    fn queue_phase_rejects_obsolete_names() {
        assert!(serde_json::from_str::<QueuePhase>(r#""checks""#).is_err());
        assert_eq!(serde_json::to_value(QueuePhase::Tests).unwrap(), "tests");
    }

    #[test]
    fn queue_test_failure_classifies_timeout_as_infrastructure() {
        let tests = failed_queue_tests(
            vec!["cargo", "nextest", "run"],
            None,
            "",
            "queue tests timed out after 1 seconds",
        );

        match classify_queue_test_failure(&tests) {
            Some(QueueTestFailureClassification::Infrastructure { reason }) => {
                assert!(reason.contains("timed out"), "{reason}");
            }
            other => panic!("expected infrastructure classification, got {other:?}"),
        }
    }

    #[test]
    fn queue_test_failure_classifies_launch_failure_as_infrastructure() {
        let tests = failed_queue_tests(
            vec!["missing-check-binary"],
            None,
            "",
            "failed to launch queue test 'missing-check-binary': program not found",
        );

        assert!(matches!(
            classify_queue_test_failure(&tests),
            Some(QueueTestFailureClassification::Infrastructure { .. })
        ));
    }

    #[test]
    fn queue_test_failure_classifies_validation_failures_as_code() {
        let cases = [
            failed_queue_tests(
                vec!["cargo", "fmt", "--check"],
                Some(1),
                "Diff in src/lib.rs:1:\n",
                "",
            ),
            failed_queue_tests(
                vec!["cargo", "clippy", "--all-targets", "--", "-D", "warnings"],
                Some(101),
                "",
                "error: this lint should be fixed\n",
            ),
            failed_queue_tests(
                vec!["cargo", "nextest", "run"],
                Some(100),
                "test failing_test ... FAILED\n",
                "",
            ),
        ];

        for tests in cases {
            assert_eq!(
                classify_queue_test_failure(&tests),
                Some(QueueTestFailureClassification::Code)
            );
        }
    }

    #[tokio::test]
    async fn queue_test_timeout_is_failed_test_result() {
        let (_temp, root) = temp_git_repo();
        let command = write_queue_test_script(
            &root,
            "hanging-queue-check",
            "ping -n 6 127.0.0.1 >nul\r\nexit /b 0".to_owned(),
            "sleep 5\nexit 0".to_owned(),
        );
        let config = ForgraConfig {
            queue: crate::harness_config::QueueConfig {
                tests: vec![command.clone()],
                test_timeout_seconds: 1,
            },
            ..ForgraConfig::default()
        };
        let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "test".to_owned(),
            },
        );

        let tests = executor
            .run_queue_tests_collect(&mut item, &root, &config)
            .await
            .unwrap();

        assert!(!tests.passed);
        assert_eq!(tests.commands.len(), 1);
        assert_eq!(tests.commands[0].command, command);
        assert_eq!(tests.commands[0].status_code, None);
        assert!(!tests.commands[0].success);
        assert!(
            tests.commands[0]
                .stderr
                .contains("queue tests timed out after 1 seconds")
        );
        assert!(matches!(
            classify_queue_test_failure(&tests),
            Some(QueueTestFailureClassification::Infrastructure { .. })
        ));
    }

    #[tokio::test]
    async fn queue_test_launch_failure_is_failed_test_result() {
        let (_temp, root) = temp_git_repo();
        let command = vec!["forgra-definitely-missing-queue-check".to_owned()];
        let config = ForgraConfig {
            queue: crate::harness_config::QueueConfig {
                tests: vec![command.clone()],
                test_timeout_seconds: 30,
            },
            ..ForgraConfig::default()
        };
        let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "test".to_owned(),
            },
        );

        let tests = executor
            .run_queue_tests_collect(&mut item, &root, &config)
            .await
            .unwrap();

        assert!(!tests.passed);
        assert_eq!(tests.commands.len(), 1);
        assert_eq!(tests.commands[0].command, command);
        assert_eq!(tests.commands[0].status_code, None);
        assert!(tests.commands[0].stderr.contains("failed to launch"));
        assert!(matches!(
            classify_queue_test_failure(&tests),
            Some(QueueTestFailureClassification::Infrastructure { .. })
        ));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_conflict_resolution_uses_isolated_worktree_and_commits() {
        check_delivery_conflict(false).await;
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_rejects_empty_reconstructed_merge_without_ai() {
        let (_temp, root) = temp_git_repo();
        if !crate::test_support::supports_direct_tree_merge(&root) {
            return;
        }
        let (store, metadata) = completed_task_delivery_fixture(&root, "unused\n");
        fs::remove_file(root.join("README.md")).unwrap();
        let deletion = GitRepo::diff_binary(&root).unwrap();
        fs::write(store.final_patch_path(), deletion).unwrap();
        commit_all(&root, "already deleted");
        let repo = GitRepo::require(&root).unwrap();
        let head = repo.head_sha().unwrap();
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::new());
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());
        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();
        let item = report.blocked.unwrap();
        assert_eq!(
            item.error.as_deref(),
            Some("rehearsed patch produced no changes")
        );
        assert!(fake.calls().is_empty());
        let item = QueueStore::new(root.clone()).read_item(item.id).unwrap();
        assert!(item.conflict_resolution.is_none());
        assert_eq!(repo.head_sha().unwrap(), head);
        repo.ensure_clean().unwrap();
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_reconstructs_modify_delete_in_rehearsal() {
        check_delivery_conflict(true).await;
    }

    async fn check_delivery_conflict(deleted: bool) {
        let (_temp, root) = temp_git_repo();
        if deleted && !crate::test_support::supports_direct_tree_merge(&root) {
            return;
        }
        let (store, mut metadata) = completed_task_delivery_fixture(&root, "run side\n");
        let plan_step = Step::harness_markdown(
            "plan",
            HarnessKind::FakeCodex,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap()
        .with_harness_role(HarnessRole::WorkflowPlan);
        let implement_step = Step::harness::<ImplementationResult>(
            "implement",
            HarnessKind::FakeCodex,
            "implement",
            vec!["plan".to_owned()],
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )
        .unwrap()
        .with_harness_role(HarnessRole::WorkflowImplement);
        let graph = WorkflowGraph::new(vec![plan_step, implement_step.clone()]).unwrap();
        metadata.prompt = "queue task delivery prompt".to_owned();
        metadata.input = Some(crate::workflows::types::WorkflowInput {
            user_prompt: "queue task delivery prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        });
        metadata.set_test_graph(graph);
        store
            .write_markdown_artifact("plan", "## Plan\n- preserve target and task edits")
            .unwrap();
        store
            .write_artifact(
                "implement",
                &json!({
                    "summary": "implementation complete",
                    "validation_summary": "queued tests not run",
                    "changed_files": ["README.md"],
                    "file_line_stats": null,
                    "patch_artifact": "02-implement/patch.patch"
                }),
                &implement_step.output_schema,
            )
            .unwrap();
        let mut persisted = store.read_metadata().unwrap();
        if !deleted {
            let mut repair = crate::artifacts::StepTaskMetadata::pending(&implement_step);
            repair.id = "rework-1".into();
            repair.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
                trigger: crate::artifacts::ReworkTrigger::Checkpoint,
                execution: persisted
                    .latest_step_execution("implement")
                    .unwrap()
                    .sequence,
            });
            let mut result = store.read_artifact("implement").unwrap();
            result["summary"] = json!("repair complete");
            repair.mark_completed(
                store
                    .write_artifact(&repair.id, &result, &implement_step.output_schema)
                    .unwrap(),
            );
            persisted = store.read_metadata().unwrap();
            persisted.steps.push(repair);
        }
        metadata.step_executions = persisted.step_executions;
        metadata.steps = persisted.steps;
        store.replace_metadata(&metadata).unwrap();
        if deleted {
            fs::remove_file(root.join("README.md")).unwrap();
        } else {
            fs::write(root.join("README.md"), "target side\n").unwrap();
        }
        commit_all(&root, "advance target");
        let id = enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap();
        if !deleted {
            // The default template omits the optional implementation context.
            let queue = QueueStore::new(root.clone());
            let mut item = queue.read_item(id).unwrap();
            item.prompt_snapshot
                .as_mut()
                .unwrap()
                .templates
                .get_mut("queue.conflict_resolution")
                .unwrap()
                .template
                .push_str("\n{{implementation_context}}");
            write_json(queue.item_path(id), &item).unwrap();
        }

        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "queue_conflict_resolution".to_owned(),
                vec![FakeAction::json_with_effects(
                    json!({
                        "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                        "summary": "resolved README"
                    }),
                    [FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "resolved\n".to_owned(),
                    )],
                )],
            ),
            (
                "queue_commit_message".to_owned(),
                vec![FakeAction::json(json!({
                    "subject": "Resolve queued apply",
                    "body": null
                }))],
            ),
        ]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert_eq!(report.processed, 2);
        assert!(report.blocked.is_none());
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "resolved\n"
        );
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );
        let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(subject.trim(), "Resolve queued apply");

        let item = QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        let rehearsed_patch_path = item
            .task_delivery_rehearsal
            .as_ref()
            .and_then(|rehearsal| rehearsal.rehearsed_patch_path.as_ref())
            .expect("rehearsed patch path");
        let resolved_patch_path = item
            .conflict_resolution
            .as_ref()
            .and_then(|conflict| conflict.resolved_patch_path.as_ref())
            .expect("resolved patch path");
        assert!(rehearsed_patch_path.exists());
        assert!(resolved_patch_path.exists());
        let rehearsed_patch = fs::read_to_string(rehearsed_patch_path).unwrap();
        let resolved_patch = fs::read_to_string(resolved_patch_path).unwrap();
        assert_eq!(rehearsed_patch, resolved_patch);
        assert!(resolved_patch.contains("resolved"));

        let requests = fake.requests();
        let resolver_request = requests
            .iter()
            .find(|request| request.step_id == "queue_conflict_resolution")
            .expect("resolver request");
        assert_ne!(resolver_request.cwd, root);
        assert!(resolver_request.timeout.is_zero());
        assert!(resolver_request.cwd.as_str().contains(".forgra"));
        assert!(resolver_request.cwd.as_str().contains("pool"));
        assert!(resolver_request.prompt.contains("## Objective"));
        assert!(resolver_request.prompt.contains("## Context"));
        assert!(resolver_request.prompt.contains("## Output Contract"));
        assert!(
            resolver_request
                .prompt
                .contains("Original request:\nqueue task delivery prompt")
        );
        assert!(resolver_request.prompt.contains("Approved plan:"));
        if !deleted {
            assert!(resolver_request.prompt.contains("Summary: repair complete"));
            assert!(!resolver_request.prompt.contains("implementation complete"));
        }
        assert!(
            resolver_request
                .prompt
                .contains("preserve target and task edits")
        );
        assert!(resolver_request.prompt.contains("Source context:"));
        assert!(
            resolver_request
                .prompt
                .contains("Conflicted paths:\n- README.md")
        );
        assert!(resolver_request.prompt.contains("Allowed edit paths:"));
        for absent in [
            "Task intent:",
            "Workflow: workflow",
            "Implementation result:",
            "Patch-touched paths:",
            "Conflict diff:",
            "diff --cc README.md",
            "Reconstructed patch",
        ] {
            assert!(
                !resolver_request.prompt.contains(absent),
                "unexpected {absent}\n{}",
                resolver_request.prompt
            );
        }
        assert_eq!(
            resolver_request.prompt.contains("Validation summary:"),
            !deleted
        );
        assert_eq!(resolver_request.prompt.contains("Changed files:"), !deleted);
        let commit_request = requests
            .iter()
            .find(|request| request.step_id == "queue_commit_message")
            .expect("commit request");
        assert!(commit_request.timeout.is_zero());
        assert_ne!(commit_request.cwd, root);
        assert!(commit_request.cwd.as_str().contains(".forgra"));
        assert!(commit_request.cwd.as_str().contains("pool"));
    }

    #[tokio::test]
    async fn queue_intent_ambiguity_waits_durably_and_accepts_an_answer() {
        let (_temp, root) = temp_git_repo();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json(json!({
                "resolved": false,
                "summary": "intent is ambiguous",
                "remaining_paths": ["README.md"],
                "blocker": {
                    "kind": "intent_ambiguity",
                    "summary": "both versions are plausible",
                    "question": "Should README keep the target wording or the task wording?"
                }
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);
        let executor = QueueExecutor::new(root.clone(), adapters);
        let repo = GitRepo::require(&root).unwrap();
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "test ambiguity".to_owned(),
            },
        );
        item.status = QueueItemStatus::Running;
        item.phase = QueuePhase::ResolvingConflicts;
        item.conflict_resolution = Some(QueueConflictResolutionMetadata {
            base_head: Some(repo.head_sha().unwrap()),
            attempt_count: 1,
            pooled_worktree_path: None,
            resolved_patch_path: None,
            failure_reason: None,
            ..Default::default()
        });
        executor.store.write_item(&item).unwrap();
        let context = QueueConflictResolutionContext {
            title: "Resolve README conflict".to_owned(),
            scope: "Only resolve README.md".to_owned(),
            source: "test conflict".to_owned(),
            task_context: None,
            target_head: repo.head_sha().unwrap(),
            conflicts: vec!["README.md".to_owned()],
            git_output: "conflict fixture".to_owned(),
        };

        let error = executor
            .run_queue_conflict_resolution_harness(&mut item, &repo, &root, &root, &context)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("waiting for a user answer"));
        assert_eq!(item.status, QueueItemStatus::WaitingForUser);
        assert_eq!(item.phase, QueuePhase::WaitingForUser);
        assert_eq!(
            item.conflict_resolution
                .as_ref()
                .and_then(|metadata| metadata.pending_question.as_deref()),
            Some("Should README keep the target wording or the task wording?")
        );

        let answered = executor
            .store
            .answer_conflict_question(item.id, "Keep the task wording.")
            .unwrap();
        assert_eq!(answered.status, QueueItemStatus::Pending);
        assert_eq!(
            answered
                .conflict_resolution
                .as_ref()
                .and_then(|metadata| metadata.question_answer.as_deref()),
            Some("Keep the task wording.")
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_nested_conflict_resolution_uses_mirrored_cwd_and_full_writable_root() {
        let (_temp, root) = temp_git_repo();
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/README.md"), "base\n").unwrap();
        commit_all(&root, "add nested readme");
        let (store, mut metadata) =
            completed_task_delivery_path_fixture(&root, "pkg/README.md", "task side\n");
        metadata.target = root.join("pkg");
        metadata.input = Some(WorkflowInput {
            user_prompt: "nested conflict".to_owned(),
            target: metadata.target.clone(),
            input: None,
            image_attachments: Vec::new(),
        });
        store.replace_metadata(&metadata).unwrap();
        fs::write(root.join("pkg/README.md"), "target side\n").unwrap();
        commit_all(&root, "advance nested target");
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "queue_conflict_resolution".to_owned(),
                vec![FakeAction::json_with_effects(
                    json!({
                        "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                        "summary": "resolved nested README"
                    }),
                    [FakeEffect::write_file_and_stage(
                        "README.md".to_owned(),
                        "resolved nested\n".to_owned(),
                    )],
                )],
            ),
            (
                "queue_commit_message".to_owned(),
                vec![FakeAction::json(json!({
                    "subject": "Resolve nested queued apply",
                    "body": null
                }))],
            ),
        ]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        assert!(report.blocked.is_none());
        assert_eq!(
            fs::read_to_string(root.join("pkg/README.md")).unwrap(),
            "resolved nested\n"
        );
        let item = QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| {
                matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
            })
            .expect("task apply item");
        let resolver_worktree = item
            .conflict_resolution
            .as_ref()
            .and_then(|conflict| conflict.pooled_worktree_path.as_ref())
            .expect("resolver worktree");
        let requests = fake.requests();
        let resolver_request = requests
            .iter()
            .find(|request| request.step_id == "queue_conflict_resolution")
            .expect("resolver request");
        assert_eq!(resolver_request.cwd, resolver_worktree.join("pkg"));
        assert_eq!(requests.len(), 2);
        for request in &requests {
            assert_eq!(request.catalog_root.as_ref(), Some(&root));
        }
        assert_eq!(
            resolver_request.workspace_writable_root.as_ref(),
            Some(resolver_worktree)
        );
        assert!(
            resolver_request
                .prompt
                .contains("Conflicted paths:\n- pkg/README.md")
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_blocks_when_original_target_cwd_no_longer_exists() {
        let (_temp, root) = temp_git_repo();
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/README.md"), "base\n").unwrap();
        commit_all(&root, "add nested readme");
        let (store, mut metadata) =
            completed_task_delivery_path_fixture(&root, "pkg/README.md", "task side\n");
        metadata.target = root.join("pkg");
        metadata.input = Some(WorkflowInput {
            user_prompt: "nested target removed".to_owned(),
            target: metadata.target.clone(),
            input: None,
            image_attachments: Vec::new(),
        });
        store.replace_metadata(&metadata).unwrap();
        fs::remove_file(root.join("pkg/README.md")).unwrap();
        crate::git::run_git_status_at(&root, ["add", "--", "pkg/README.md"]).unwrap();
        crate::git::run_git_status_at(&root, ["commit", "-m", "remove nested cwd"]).unwrap();
        fs::remove_dir(root.join("pkg")).unwrap();
        assert!(!metadata.target.exists());
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let report = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("task launch cwd no longer exists"))
        );
        assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_blocks_when_stale_retry_removes_original_target_cwd() {
        let (_temp, root) = temp_git_repo();
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/README.md"), "base\n").unwrap();
        commit_all(&root, "add nested readme");
        let (store, mut metadata) =
            completed_task_delivery_path_fixture(&root, "pkg/README.md", "task side\n");
        metadata.target = root.join("pkg");
        metadata.input = Some(WorkflowInput {
            user_prompt: "nested target removed during retry".to_owned(),
            target: metadata.target.clone(),
            input: None,
            image_attachments: Vec::new(),
        });
        store.replace_metadata(&metadata).unwrap();
        let marker = root.join(".forgra").join("remove-nested-once.marker");
        let command = remove_nested_target_once_command(
            &root,
            "remove-nested-once-check",
            &marker,
            "pkg",
            "pkg/README.md",
        );
        write_queue_tests_config(&root, vec![command]);
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Discarded stale nested message",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake.clone());

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error.contains("task launch cwd no longer exists"))
        );
        assert!(!metadata.target.exists());
        assert_eq!(
            fake.requests()
                .iter()
                .filter(|request| request.step_id == "queue_commit_message")
                .count(),
            1
        );
        let logs = QueueStore::new(root.clone()).read_logs(blocked.id).unwrap();
        assert!(logs.contains("retrying task delivery rehearsal"));
        assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn failed_queue_conflict_resolution_preserves_pool_and_leaves_target_clean() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) = completed_task_delivery_fixture(&root, "run side\n");
        fs::write(root.join("README.md"), "target side\n").unwrap();
        commit_all(&root, "advance target");
        let repo = GitRepo::require(&root).unwrap();
        let base_head = repo.head_sha().unwrap();
        let queue_store = QueueStore::new(root.clone());
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        let resolver_step = queue_resolver_pool_step_id(item.id);
        let resolver_worktree = repo
            .acquire_resolver_worktree(metadata.id, &resolver_step, &base_head)
            .unwrap();
        let patch_path = store
            .patch_path_for_step(&metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap();
        let apply = GitRepo::apply_patch_three_way_at(&resolver_worktree, &patch_path).unwrap();
        assert!(!apply.success);
        item.status = QueueItemStatus::Conflict;
        item.phase = QueuePhase::ResolvingConflicts;
        item.error = Some(AI_CONFLICT_RECOVERY_FAILED_ERROR.to_owned());
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some(base_head.clone()),
            attempt_count: 1,
            pooled_worktree_path: Some(resolver_worktree.clone()),
            rehearsed_patch_path: None,
            failure_reason: Some("conflicts remain after AI resolution attempt".to_owned()),
            target_head_ref: None,
            target_replay_started: false,
        });
        item.conflict_resolution = Some(QueueConflictResolutionMetadata {
            base_head: Some(base_head),
            attempt_count: 1,
            pooled_worktree_path: Some(resolver_worktree.clone()),
            resolved_patch_path: None,
            failure_reason: Some("conflicts remain after AI resolution attempt".to_owned()),
            ..Default::default()
        });
        queue_store.write_item(&item).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "target side\n"
        );
        assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());

        let item = queue_store.read_item(item.id).unwrap();
        let conflict = item
            .conflict_resolution
            .as_ref()
            .expect("conflict metadata");
        assert!(conflict.failure_reason.is_some());
        let resolver_worktree = conflict
            .pooled_worktree_path
            .as_ref()
            .expect("resolver worktree path")
            .clone();
        assert!(resolver_worktree.exists());
        assert!(GitRepo::conflicted_paths_at(&root).unwrap().is_empty());
        assert!(
            GitRepo::conflicted_paths_at(&resolver_worktree)
                .unwrap()
                .contains(&"README.md".to_owned())
        );
        let slot_id = resolver_worktree.file_name().expect("pool slot id");
        let lease_path = resolver_worktree
            .parent()
            .expect("pool root")
            .join(format!("{slot_id}.lease"));
        assert!(lease_path.exists());

        fs::write(resolver_worktree.join("README.md"), "manual resolution\n").unwrap();
        crate::git::run_git_checked_at(&resolver_worktree, ["add", "--", "README.md"]).unwrap();
        let retried = queue_store.retry_item(item.id).unwrap();
        assert!(retried.conflict_resolution.is_some());
        assert!(lease_path.exists());

        let retry_fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Apply manual conflict resolution",
                "body": null
            }))],
        )]));
        let mut retry_adapters = HarnessAdapterMap::new();
        retry_adapters.insert(HarnessKind::Codex, retry_fake.clone());
        let retry_report = QueueExecutor::new(root.clone(), retry_adapters)
            .drain()
            .await
            .unwrap();

        assert!(retry_report.blocked.is_none());
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "manual resolution\n"
        );
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );
        assert_eq!(
            queue_store.read_item(item.id).unwrap().status,
            QueueItemStatus::Succeeded
        );
        assert_eq!(
            retry_fake
                .requests()
                .iter()
                .filter(|request| request.step_id == "queue_conflict_resolution")
                .count(),
            0
        );
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_delivery_retry_releases_stale_retained_conflict_and_rehearses_current_head() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "run side\n");
        fs::write(root.join("README.md"), "target side\n").unwrap();
        commit_all(&root, "advance target");
        let stale_base_head = GitRepo::require(&root).unwrap().head_sha().unwrap();
        let queue_store = QueueStore::new(root.clone());
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id: metadata.id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task {
                task_id: metadata.id,
            },
        );
        let stale_worktree = GitRepo::require(&root)
            .unwrap()
            .acquire_pooled_worktree(metadata.id, &queue_resolver_pool_step_id(item.id))
            .unwrap();
        item.status = QueueItemStatus::Conflict;
        item.phase = QueuePhase::ResolvingConflicts;
        item.error = Some(AI_CONFLICT_RECOVERY_FAILED_ERROR.to_owned());
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some(stale_base_head.clone()),
            attempt_count: 1,
            pooled_worktree_path: Some(stale_worktree.clone()),
            rehearsed_patch_path: None,
            failure_reason: Some("conflicts remain after AI resolution attempt".to_owned()),
            target_head_ref: None,
            target_replay_started: false,
        });
        item.conflict_resolution = Some(QueueConflictResolutionMetadata {
            base_head: Some(stale_base_head),
            attempt_count: 1,
            pooled_worktree_path: Some(stale_worktree.clone()),
            resolved_patch_path: None,
            failure_reason: Some("conflicts remain after AI resolution attempt".to_owned()),
            ..Default::default()
        });
        queue_store.write_item(&item).unwrap();
        assert_pool_slot_leased_to(
            &stale_worktree,
            metadata.id,
            &queue_resolver_pool_step_id(item.id),
        );

        fs::write(root.join("README.md"), "initial\n").unwrap();
        commit_all(&root, "restore target base");
        queue_store.retry_item(item.id).unwrap();

        let retry_fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "queue_conflict_resolution".to_owned(),
                vec![FakeAction::fail("second AI should not run".to_owned())],
            ),
            (
                "queue_commit_message".to_owned(),
                vec![FakeAction::json(json!({
                    "subject": "Apply after stale retained conflict",
                    "body": null
                }))],
            ),
        ]));
        let mut retry_adapters = HarnessAdapterMap::new();
        retry_adapters.insert(HarnessKind::Codex, retry_fake.clone());
        let retry_report = QueueExecutor::new(root.clone(), retry_adapters)
            .drain()
            .await
            .unwrap();

        assert!(retry_report.blocked.is_none());
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "run side\n"
        );
        let repo = GitRepo::require(&root).unwrap();
        assert!(
            repo.is_clean().unwrap(),
            "{}",
            repo.status_porcelain().unwrap()
        );
        assert_pool_slot_idle(&stale_worktree);
        let requests = retry_fake.requests();
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.step_id == "queue_conflict_resolution")
                .count(),
            0
        );
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.step_id == "queue_commit_message")
                .count(),
            1
        );
        let logs = queue_store.read_logs(item.id).unwrap();
        assert!(logs.contains("preserved task delivery conflict base HEAD"));
        assert!(logs.contains("retrying task delivery rehearsal"));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn queue_test_out_of_scope_resolver_edit_blocks_before_target_apply() {
        let (_temp, root) = temp_git_repo();
        let (_store, metadata) = completed_task_delivery_fixture(&root, "run side\n");
        fs::write(root.join("README.md"), "target side\n").unwrap();
        commit_all(&root, "advance target");

        let config_path = root.join(".forgra").join("config.json");
        fs::write(
            &config_path,
            serde_json::to_string_pretty(&json!({
                "queue": {
                    "tests": [[
                        "git",
                        "mv",
                        "-f",
                        "README.md",
                        "OUT_OF_SCOPE.txt"
                    ]]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                json!({
                    "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                    "summary": "resolved README"
                }),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved\n".to_owned(),
                )],
            )],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);

        let report = QueueExecutor::new(root.clone(), adapters)
            .drain()
            .await
            .unwrap();

        let blocked = report.blocked.expect("blocked queue item");
        assert_eq!(blocked.status, QueueItemStatus::Conflict);
        assert!(
            blocked
                .error
                .as_deref()
                .is_some_and(|error| error == AI_CONFLICT_RECOVERY_FAILED_ERROR)
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "target side\n"
        );
        assert!(!root.join("OUT_OF_SCOPE.txt").exists());
        assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());

        let queue_store = QueueStore::new(root.clone());
        let item = queue_store.read_item(blocked.id).unwrap();
        let conflict = item
            .conflict_resolution
            .as_ref()
            .expect("conflict metadata");
        assert!(conflict.resolved_patch_path.is_none());
        assert!(
            conflict
                .failure_reason
                .as_deref()
                .is_some_and(|failure| failure.contains("OUT_OF_SCOPE.txt"))
        );
    }

    #[test]
    fn retry_preserves_rehearsed_patch_after_target_replay_started() {
        let (_temp, root) = temp_git_repo();
        let queue_store = QueueStore::new(root.clone());
        let patch_path = queue_store.rehearsed_patch_path(Uuid::new_v4(), 1);
        fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        fs::write(&patch_path, "diff --git a/README.md b/README.md\n").unwrap();

        let task_id = Uuid::new_v4();
        let mut metadata = crate::artifacts::TaskMetadata::new(
            "ask",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.id = task_id;
        metadata.status = crate::artifacts::TaskStatus::Completed;
        crate::artifacts::ArtifactStore::create(&root, &metadata).unwrap();
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        item.status = QueueItemStatus::Blocked;
        item.phase = QueuePhase::Staging;
        item.error = Some("index lock".to_owned());
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some("HEAD".to_owned()),
            attempt_count: 1,
            pooled_worktree_path: Some(root.join(".forgra").join("worktrees").join("pooled")),
            rehearsed_patch_path: Some(patch_path.clone()),
            failure_reason: Some("staging failed".to_owned()),
            target_head_ref: Some(format!("refs/heads/{}", current_branch(&root))),
            target_replay_started: true,
        });
        queue_store.write_item(&item).unwrap();

        let retried = queue_store.retry_item(item.id).unwrap();

        assert_eq!(retried.status, QueueItemStatus::Pending);
        assert!(retried.error.is_none());
        assert!(patch_path.exists());
        let rehearsal = retried
            .task_delivery_rehearsal
            .as_ref()
            .expect("preserved rehearsal metadata");
        assert!(rehearsal.target_replay_started);
        assert_eq!(rehearsal.rehearsed_patch_path.as_ref(), Some(&patch_path));
        assert!(rehearsal.pooled_worktree_path.is_none());
        assert!(rehearsal.failure_reason.is_none());
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn role_override_constructor_applies_to_queue_commit_message() {
        let (_temp, root) = temp_git_repo();
        fs::write(root.join("README.md"), "changed\n").unwrap();
        enqueue_selected_paths_commit(&root, vec!["README.md".to_owned()]).unwrap();

        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Update readme",
                "body": null
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Antigravity, fake.clone());

        QueueStore::new(root.clone()).recover_interrupted().unwrap();
        QueueExecutor::with_role_overrides(
            root.clone(),
            adapters,
            BTreeMap::from([(
                HarnessRole::Git,
                HarnessProfile {
                    opencode_agent: None,
                    harness: HarnessKind::Antigravity,
                    model: Some("Gemini 4 Neon".to_owned()),
                    effort: Some("High".to_owned()),
                    codex_service_tier: None,
                    codex_sandbox: None,
                    approval_policy: None,
                },
            )]),
        )
        .drain()
        .await
        .unwrap();

        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].harness, HarnessKind::Antigravity);
        // The legacy role override resolves to the current catalog name.
        assert_eq!(requests[0].options.model.as_deref(), Some("Gemini Neon"));
        assert_eq!(requests[0].options.effort.as_deref(), Some("High"));
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_pr_payload_uses_configured_repo_branch_head_title_and_body() {
        let (_temp, root) = temp_git_repo();
        configure_local_origin(&root);
        write_default_code_host_config(&root, "target-owner/target-repo", Some("main"));
        let (store, metadata) = completed_task_delivery_fixture(&root, "payload PR\n");
        let api = Arc::new(CapturingGitHubApiForQueue::default());

        let report = run_pr_queue_with_capture(
            &root,
            metadata.id,
            "forgra/task-payload",
            None,
            "Apply payload PR",
            Some("Payload body"),
            api.clone(),
        )
        .await;

        assert!(report.blocked.is_none());
        let payloads = api.payloads();
        assert_eq!(payloads.len(), 1);
        let payload = &payloads[0];
        assert_eq!(payload.repo, repo_slug("target-owner/target-repo"));
        crate::checkout_gate::check_snapshot(&root, &root).unwrap();
        assert_eq!(payload.head, "forgra/task-payload");
        assert_eq!(payload.base, "main");
        assert_eq!(payload.title, "Apply payload PR");
        assert_eq!(
            payload.body,
            format!("Payload body\n\nForgra task: {}", metadata.id)
        );
        let delivered = store.read_metadata().unwrap();
        assert_eq!(delivered.status, TaskStatus::Completed);
        assert!(delivered.pull_request.is_some());
        assert!(
            delivered
                .git_commit
                .as_ref()
                .is_some_and(|commit| commit.branch.as_deref() == Some("forgra/task-payload"))
        );
    }

    #[test]
    fn task_pr_blocks_when_origin_push_github_repo_differs_from_pr_repo() {
        let (_temp, root) = temp_git_repo();
        configure_local_origin(&root);
        crate::git::run_git_checked_at(
            &root,
            [
                "remote",
                "set-url",
                "--push",
                "origin",
                "https://github.com/origin-owner/origin-repo.git",
            ],
        )
        .unwrap();
        let executor = QueueExecutor::new(root.clone(), HarnessAdapterMap::new());
        let repo = GitRepo::require(&root).unwrap();
        let task_id = Uuid::new_v4();
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::PullRequest {
                    branch: Some("forgra/mismatch".to_owned()),
                    base_branch: None,
                },
            },
            QueueItemSource::Task { task_id },
        );

        let error = executor
            .validate_pr_origin_push_repo(&mut item, &repo, &repo_slug("target-owner/target-repo"))
            .unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("target-owner/target-repo"));
        assert!(error.contains("origin-owner/origin-repo"));
        assert_eq!(item.status, QueueItemStatus::Blocked);
        assert!(
            item.error
                .as_deref()
                .is_some_and(|error| error.contains("origin-owner/origin-repo"))
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "initial\n"
        );
        assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());
    }

    #[test]
    fn task_pr_base_branch_precedence_uses_requested_configured_then_repo_default() {
        let mut default_branch_calls = 0;
        for (requested_base, configured_base, expected_base) in [
            (
                Some("requested-base"),
                Some("configured-base"),
                "requested-base",
            ),
            (None, Some("configured-base"), "configured-base"),
            (None, None, "repo-default"),
        ] {
            let selected = select_task_pr_base_branch(
                requested_base.map(str::to_owned),
                configured_base.map(str::to_owned),
                || {
                    default_branch_calls += 1;
                    Ok("repo-default".to_owned())
                },
            )
            .unwrap();
            assert_eq!(selected, expected_base);
        }
        assert_eq!(default_branch_calls, 1);
    }

    #[test]
    fn task_pr_body_only_closes_github_issue_from_same_target_repo() {
        let task_id = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa").unwrap();
        let target_repo = repo_slug("target-owner/target-repo");
        let github_source = GitHubTaskSource {
            repo: target_repo.clone(),
            issue_id: 1001,
            issue_number: 42,
            issue_url: "https://github.com/target-owner/target-repo/issues/42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
        };
        let github_tracker = TrackerItemSource::from_github_task_source(
            Some(crate::connectors::DEFAULT_GITHUB_CONNECTOR_ID.to_owned()),
            &github_source,
        );
        let same_repo_closing =
            github_closing_issue_for_pr(Some(&github_tracker), Some(&github_source), &target_repo);
        let same_repo_body = tracker_pr_body_with_github_closing_issue(
            task_id,
            Some("Commit details"),
            Some(&github_tracker),
            same_repo_closing.as_deref(),
        );
        assert_eq!(
            same_repo_body,
            format!(
                "Commit details\n\nForgra task: {task_id}\n\nTracker: https://github.com/target-owner/target-repo/issues/42\n\nCloses #42"
            )
        );

        let other_github_source = GitHubTaskSource {
            repo: repo_slug("other-owner/other-repo"),
            issue_id: 1002,
            issue_number: 43,
            issue_url: "https://github.com/other-owner/other-repo/issues/43".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
        };
        let other_github_tracker = TrackerItemSource::from_github_task_source(
            Some(crate::connectors::DEFAULT_GITHUB_CONNECTOR_ID.to_owned()),
            &other_github_source,
        );
        let different_repo_closing = github_closing_issue_for_pr(
            Some(&other_github_tracker),
            Some(&other_github_source),
            &target_repo,
        );
        let different_repo_body = tracker_pr_body_with_github_closing_issue(
            task_id,
            Some("Commit details"),
            Some(&other_github_tracker),
            different_repo_closing.as_deref(),
        );
        assert_eq!(
            different_repo_body,
            format!(
                "Commit details\n\nForgra task: {task_id}\n\nTracker: https://github.com/other-owner/other-repo/issues/43"
            )
        );

        let linear_tracker = TrackerItemSource {
            connector_id: Some("linear-main".to_owned()),
            provider: TrackerProvider::Linear,
            remote_id: "lin-1".to_owned(),
            remote_key: "ENG-42".to_owned(),
            url: "https://linear.app/acme/issue/ENG-42/fix".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
        };
        let linear_body = tracker_pr_body_with_github_closing_issue(
            task_id,
            Some("Commit details"),
            Some(&linear_tracker),
            None,
        );
        assert_eq!(
            linear_body,
            format!(
                "Commit details\n\nForgra task: {task_id}\n\nTracker: https://linear.app/acme/issue/ENG-42/fix"
            )
        );

        let jira_tracker = TrackerItemSource {
            connector_id: Some("jira-main".to_owned()),
            provider: TrackerProvider::Jira,
            remote_id: "10001".to_owned(),
            remote_key: "FGR-7".to_owned(),
            url: "https://example.atlassian.net/browse/FGR-7".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
        };
        let jira_body = tracker_pr_body_with_github_closing_issue(
            task_id,
            Some("Commit details"),
            Some(&jira_tracker),
            None,
        );
        assert_eq!(
            jira_body,
            format!(
                "Commit details\n\nForgra task: {task_id}\n\nTracker: https://example.atlassian.net/browse/FGR-7"
            )
        );
    }

    #[test]
    fn task_pr_blocks_on_push_failure_without_touching_target() {
        let (_temp, root) = temp_git_repo();
        let repo = GitRepo::require(&root).unwrap();
        let task_id = Uuid::new_v4();
        let queue_store = QueueStore::new(root.clone());
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::PullRequest {
                    branch: Some("forgra/issue-10-run-side".to_owned()),
                    base_branch: Some("main".to_owned()),
                },
            },
            QueueItemSource::Task { task_id },
        );
        let rehearsal_worktree = repo
            .acquire_pooled_worktree(task_id, &queue_resolver_pool_step_id(item.id))
            .unwrap();
        item.status = QueueItemStatus::Blocked;
        item.error = Some("git push failed: missing remote".to_owned());
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some(repo.head_sha().unwrap()),
            attempt_count: 1,
            pooled_worktree_path: Some(rehearsal_worktree.clone()),
            rehearsed_patch_path: None,
            failure_reason: None,
            target_head_ref: None,
            target_replay_started: false,
        });
        queue_store.write_item(&item).unwrap();
        assert_pool_slot_leased_to(
            &rehearsal_worktree,
            task_id,
            &queue_resolver_pool_step_id(item.id),
        );

        let cancelled = queue_store.cancel_item(item.id).unwrap();
        assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
        assert!(cancelled.task_delivery_rehearsal.is_some());
        assert_pool_slot_idle(&rehearsal_worktree);
    }

    #[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
    #[tokio::test]
    async fn task_pr_push_failure_redacts_live_blocker_and_persisted_artifacts() {
        let (_temp, root) = temp_git_repo();
        let remote = configure_local_origin(&root);
        write_default_code_host_config(&root, "owner/repo", Some("main"));
        let token = "ghp_abcdefghijklmnopqrstuvwxyz1234567890";
        let secret_url = "https://user:password@example.com/private.git";
        write_failing_pre_receive_hook(&remote, token, secret_url);
        let (_store, metadata) = completed_task_delivery_fixture(&root, "redacted PR\n");
        enqueue_task_pr(
            &root,
            metadata.id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some("forgra/redacted-pr".to_owned()),
            Some("main".to_owned()),
        )
        .unwrap();

        let report = QueueExecutor::new(
            root.clone(),
            commit_message_adapters("Apply redacted PR", None),
        )
        .with_github_api(Arc::new(FakeGitHubApiForQueue))
        .drain()
        .await
        .unwrap();

        let blocked = report.blocked.expect("blocked PR item");
        assert_eq!(blocked.status, QueueItemStatus::Blocked);
        let error = blocked.error.as_deref().expect("blocked error");
        assert!(error.contains("git push failed"));
        assert!(error.contains("Authorization: Bearer [REDACTED]"));
        assert!(error.contains("https://[REDACTED]@example.com/private.git"));
        assert!(!error.contains(token));
        assert!(!error.contains("user:password"));
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "initial\n"
        );
        assert!(GitRepo::require(&root).unwrap().is_clean().unwrap());

        let queue_store = QueueStore::new(root.clone());
        let blocked_item = queue_store.read_item(blocked.id).unwrap();
        let rehearsal_worktree = blocked_item
            .task_delivery_rehearsal
            .as_ref()
            .and_then(|rehearsal| rehearsal.pooled_worktree_path.as_ref())
            .expect("blocked PR rehearsal worktree")
            .clone();
        assert_pool_slot_leased_to(
            &rehearsal_worktree,
            metadata.id,
            &queue_resolver_pool_step_id(blocked.id),
        );
        let cancelled = queue_store.cancel_item(blocked.id).unwrap();
        assert_eq!(cancelled.status, QueueItemStatus::Cancelled);
        assert!(cancelled.task_delivery_rehearsal.is_some());
        assert_pool_slot_idle(&rehearsal_worktree);

        let item_json = fs::read_to_string(queue_store.item_path(blocked.id)).unwrap();
        assert!(item_json.contains("Authorization: Bearer [REDACTED]"));
        assert!(item_json.contains("https://[REDACTED]@example.com/private.git"));
        assert!(!item_json.contains(token));
        assert!(!item_json.contains("user:password"));

        let logs = queue_store.read_logs(blocked.id).unwrap();
        assert!(logs.contains("Authorization: Bearer [REDACTED]"));
        assert!(logs.contains("https://[REDACTED]@example.com/private.git"));
        assert!(!logs.contains(token));
        assert!(!logs.contains("user:password"));
    }

    #[test]
    fn task_pr_reuses_branch_without_leaving_it_checked_out_in_pool() {
        let (_temp, root) = temp_utf8_dir();
        let api = ReusingGitHubApiForQueue::default();
        let repo = repo_slug("owner/repo");
        let branch = "forgra/issue-10-run-side".to_owned();
        let first_task_id = Uuid::new_v4();
        let second_task_id = Uuid::new_v4();

        let first = create_or_update_pull_request(
            &root,
            &api,
            UpsertGitHubPullRequest {
                code_host_connector_id: "github-prs".to_owned(),
                task_id: first_task_id,
                repo: repo.clone(),
                branch: branch.clone(),
                base_branch: "main".to_owned(),
                title: "Apply first PR".to_owned(),
                body: "first body".to_owned(),
            },
        )
        .unwrap();
        let second = create_or_update_pull_request(
            &root,
            &api,
            UpsertGitHubPullRequest {
                code_host_connector_id: "github-prs".to_owned(),
                task_id: second_task_id,
                repo: repo.clone(),
                branch: branch.clone(),
                base_branch: "main".to_owned(),
                title: "Apply second PR".to_owned(),
                body: "second body".to_owned(),
            },
        )
        .unwrap();

        assert_eq!(first.number, second.number);
        assert_eq!(api.creates.load(Ordering::SeqCst), 1);
        assert_eq!(api.updates.load(Ordering::SeqCst), 1);
        let pr_state = load_connector_state(&root, "github-prs").unwrap();
        assert_eq!(pr_state.created_pr_links.len(), 2);
        assert_eq!(
            pr_state
                .created_pr_links
                .get(&first_task_id)
                .map(|link| link.branch.as_str()),
            Some(branch.as_str())
        );
        assert_eq!(
            pr_state
                .created_pr_links
                .get(&second_task_id)
                .map(|link| link.branch.as_str()),
            Some(branch.as_str())
        );
    }

    #[derive(Debug, Clone, Copy)]
    enum DirectGitConflictCase {
        Merge,
    }

    impl DirectGitConflictCase {
        fn label(self) -> &'static str {
            match self {
                Self::Merge => "merge",
            }
        }
    }

    #[test]
    fn direct_conflict_operation_classifies_known_states_and_apply_three_way() {
        struct Case {
            states: &'static [&'static str],
            args: &'static [&'static str],
            expected: Option<DirectConflictOperation>,
        }

        for case in [
            Case {
                states: &["CHERRY_PICK_HEAD"],
                args: &["status"],
                expected: Some(DirectConflictOperation::CherryPick),
            },
            Case {
                states: &["REVERT_HEAD"],
                args: &["status"],
                expected: Some(DirectConflictOperation::Revert),
            },
            Case {
                states: &["MERGE_HEAD"],
                args: &["status"],
                expected: Some(DirectConflictOperation::Merge),
            },
            Case {
                states: &["rebase-merge"],
                args: &["status"],
                expected: Some(DirectConflictOperation::Rebase),
            },
            Case {
                states: &["rebase-apply"],
                args: &["rebase", "upstream"],
                expected: Some(DirectConflictOperation::Rebase),
            },
            Case {
                states: &["rebase-apply"],
                args: &["am", "--3way", "patch.mbox"],
                expected: Some(DirectConflictOperation::Am),
            },
            Case {
                states: &[],
                args: &["apply", "--3way", "task.patch"],
                expected: Some(DirectConflictOperation::ApplyThreeWay),
            },
            Case {
                states: &[],
                args: &["status"],
                expected: None,
            },
        ] {
            let args = case
                .args
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect::<Vec<_>>();
            let operation = direct_conflict_operation_from_state(Some(&args), |path| {
                Ok(case.states.contains(&path))
            })
            .unwrap();
            assert_eq!(operation, case.expected);
        }

        assert_eq!(DirectConflictOperation::Merge.label(), "merge");
        assert_eq!(
            DirectConflictOperation::CherryPick.continue_args().unwrap(),
            &["-c", "core.editor=true", "cherry-pick", "--continue"]
        );
        assert!(
            DirectConflictOperation::ApplyThreeWay
                .continue_args()
                .is_none()
        );
    }

    fn resolved_response(summary: &str) -> serde_json::Value {
        json!({
            "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
            "summary": summary
        })
    }

    fn repo_slug(slug: &str) -> GitHubRepo {
        GitHubRepo::parse(slug).unwrap()
    }

    fn configure_local_origin(root: &Utf8Path) -> Utf8PathBuf {
        GitRepo::require(root)
            .unwrap()
            .ensure_forgra_excluded()
            .unwrap();
        let remote = root.join(".forgra").join("origin.git");
        crate::git::run_git_checked_at(root, ["init", "--bare", remote.as_str()]).unwrap();
        crate::git::run_git_checked_at(root, ["remote", "add", "origin", remote.as_str()]).unwrap();
        remote
    }

    fn write_failing_pre_receive_hook(remote: &Utf8Path, token: &str, secret_url: &str) {
        let hook_path = remote.join("hooks").join("pre-receive");
        fs::write(
            &hook_path,
            format!(
                "#!/bin/sh\nprintf '%s\\n' 'Authorization: Bearer {token}' >&2\nprintf '%s\\n' '{secret_url}' >&2\nexit 1\n"
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mut permissions = fs::metadata(&hook_path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook_path, permissions).unwrap();
        }
    }

    fn write_default_code_host_config(root: &Utf8Path, repo: &str, base_branch: Option<&str>) {
        fs::create_dir_all(forgra_root(root)).unwrap();
        let mut code_host = json!({
            "enabled": true,
            "provider": "github",
            "repo": repo,
            "pr_mode": "pull_request"
        });
        if let Some(base_branch) = base_branch {
            code_host["base_branch"] = json!(base_branch);
        }
        fs::write(
            forgra_root(root).join("tui.json"),
            serde_json::to_string_pretty(&json!({
                "connectors": {
                    "default_code_host": "github-prs",
                    "code_hosts": {
                        "github-prs": code_host
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
    }

    fn write_codex_trust_queue_config(root: &Utf8Path, text: &str) {
        let path = crate::harness_config::config_path(root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn commit_message_adapters(subject: &str, body: Option<&str>) -> HarnessAdapterMap {
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": subject,
                "body": body
            }))],
        )]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, fake);
        adapters
    }

    fn persist_started_replay_queue_item(
        root: &Utf8Path,
        task_id: Uuid,
        base_head: &str,
        source_patch_path: &Utf8Path,
        generated_subject: Option<&str>,
        running: bool,
    ) -> (QueueStore, Uuid, Utf8PathBuf) {
        let queue_store = QueueStore::new(root.to_path_buf());
        let mut item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
                destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
            },
            QueueItemSource::Task { task_id },
        );
        if let Some(subject) = generated_subject {
            item.generated_commit_message = Some(QueueCommitMessage {
                subject: subject.to_owned(),
                body: None,
            });
        }
        let rehearsed_patch_path = queue_store.rehearsed_patch_path(item.id, 1);
        fs::create_dir_all(rehearsed_patch_path.parent().unwrap()).unwrap();
        fs::copy(source_patch_path, &rehearsed_patch_path).unwrap();
        item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
            base_head: Some(base_head.to_owned()),
            attempt_count: 1,
            pooled_worktree_path: None,
            rehearsed_patch_path: Some(rehearsed_patch_path.clone()),
            failure_reason: None,
            target_head_ref: Some(format!("refs/heads/{}", current_branch(root))),
            target_replay_started: true,
        });
        if running {
            item.mark_running();
        }
        let item_id = item.id;
        queue_store.write_item(&item).unwrap();
        (queue_store, item_id, rehearsed_patch_path)
    }

    fn persist_dirty_started_replay_queue_item(
        root: &Utf8Path,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        generated_subject: &str,
        generated_body: Option<&str>,
    ) -> (QueueStore, Uuid, Utf8PathBuf) {
        let base_head = GitRepo::require(root).unwrap().head_sha().unwrap();
        let patch_path = store
            .patch_path_for_step(metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
            .unwrap();
        let (queue_store, item_id, rehearsed_patch_path) = persist_started_replay_queue_item(
            root,
            metadata.id,
            &base_head,
            &patch_path,
            None,
            false,
        );
        let mut item = queue_store.read_item(item_id).unwrap();
        item.generated_commit_message = Some(QueueCommitMessage {
            subject: generated_subject.to_owned(),
            body: generated_body.map(str::to_owned),
        });
        queue_store.write_item(&item).unwrap();
        let apply = GitRepo::apply_patch_clean_at(root, &rehearsed_patch_path).unwrap();
        assert!(apply.success, "{}", apply.stderr);
        (queue_store, item_id, rehearsed_patch_path)
    }

    async fn run_pr_queue_with_capture(
        root: &Utf8Path,
        task_id: Uuid,
        branch: &str,
        base_branch: Option<&str>,
        subject: &str,
        body: Option<&str>,
        api: Arc<CapturingGitHubApiForQueue>,
    ) -> QueueDrainReport {
        enqueue_task_pr(
            root,
            task_id,
            crate::artifacts::FINAL_PATCH_SELECTOR,
            Some(branch.to_owned()),
            base_branch.map(str::to_owned),
        )
        .unwrap();
        QueueExecutor::new(root.to_path_buf(), commit_message_adapters(subject, body))
            .with_github_api(api)
            .drain()
            .await
            .unwrap()
    }

    fn write_test_drain_lock(store: &QueueStore, value: serde_json::Value) {
        store.ensure().unwrap();
        write_json(store.drain_lock_path(), &value).unwrap();
    }

    fn current_branch(root: &Utf8Path) -> String {
        crate::git::run_git_at(root, ["rev-parse", "--abbrev-ref", "HEAD"])
            .unwrap()
            .trim()
            .to_owned()
    }

    fn commit_readme(root: &Utf8Path, contents: &str, message: &str) -> String {
        fs::write(root.join("README.md"), contents).unwrap();
        commit_all(root, message);
        GitRepo::require(root).unwrap().head_sha().unwrap()
    }

    fn prepare_side_branch_conflict(
        root: &Utf8Path,
        branch: &str,
        side_contents: &str,
        target_contents: &str,
    ) -> String {
        let base_branch = current_branch(root);
        crate::git::run_git_checked_at(root, ["checkout", "-b", branch]).unwrap();
        let side_sha = commit_readme(root, side_contents, branch);
        crate::git::run_git_checked_at(root, ["checkout", base_branch.as_str()]).unwrap();
        commit_readme(root, target_contents, "target side");
        side_sha
    }

    fn prepare_direct_git_conflict(root: &Utf8Path, case: DirectGitConflictCase) -> Vec<String> {
        match case {
            DirectGitConflictCase::Merge => {
                prepare_side_branch_conflict(root, "merge-side", "merge side\n", "target side\n");
                vec!["merge".to_owned(), "merge-side".to_owned()]
            }
        }
    }

    fn prepare_apply_three_way_conflict_patch(
        root: &Utf8Path,
        side_contents: &str,
        target_contents: &str,
    ) -> Utf8PathBuf {
        let side_sha =
            prepare_side_branch_conflict(root, "apply-side", side_contents, target_contents);
        let parent = format!("{side_sha}^");
        let patch = crate::git::run_git_checked_at(
            root,
            [
                "diff",
                "--full-index",
                "--binary",
                parent.as_str(),
                side_sha.as_str(),
                "--",
                "README.md",
            ],
        )
        .unwrap()
        .stdout;
        let patch_path = root.join(".forgra").join("apply-side.patch");
        fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        fs::write(&patch_path, patch).unwrap();
        patch_path
    }

    fn configure_remote_with_conflicting_update(root: &Utf8Path) {
        let parent = root.parent().expect("temp repo parent");
        let name = root.file_name().unwrap_or("repo");
        let remote = parent.join(format!("{name}-remote.git"));
        let remote_work = parent.join(format!("{name}-remote-work"));
        let branch = current_branch(root);
        crate::git::run_git_checked_at(root, ["clone", "--bare", ".", remote.as_str()]).unwrap();
        crate::git::run_git_checked_at(root, ["remote", "add", "origin", remote.as_str()]).unwrap();
        crate::git::run_git_checked_at(root, ["fetch", "origin"]).unwrap();
        let upstream = format!("origin/{branch}");
        crate::git::run_git_checked_at(root, ["branch", "--set-upstream-to", upstream.as_str()])
            .unwrap();
        crate::git::run_git_checked_at(root, ["clone", remote.as_str(), remote_work.as_str()])
            .unwrap();
        crate::git::run_git_checked_at(&remote_work, ["config", "user.email", "test@example.com"])
            .unwrap();
        crate::git::run_git_checked_at(&remote_work, ["config", "user.name", "Test User"]).unwrap();
        commit_readme(&remote_work, "remote side\n", "remote side");
        crate::git::run_git_checked_at(&remote_work, ["push", "origin", branch.as_str()]).unwrap();
    }

    fn write_queue_tests_config(root: &Utf8Path, tests: Vec<Vec<String>>) {
        fs::create_dir_all(root.join(".forgra")).unwrap();
        fs::write(
            root.join(".forgra").join("config.json"),
            serde_json::to_string_pretty(&json!({
                "queue": {
                    "tests": tests
                }
            }))
            .unwrap(),
        )
        .unwrap();
    }

    fn failed_queue_tests(
        command: Vec<&str>,
        status_code: Option<i32>,
        stdout: &str,
        stderr: &str,
    ) -> RunTestsResult {
        RunTestsResult {
            passed: false,
            summary: "1 of 1 queue test command(s) failed".to_owned(),
            commands: vec![TestCommandResult {
                command: command.into_iter().map(str::to_owned).collect(),
                status_code,
                success: false,
                stdout: stdout.to_owned(),
                stderr: stderr.to_owned(),
            }],
        }
    }

    fn write_queue_test_script(
        root: &Utf8Path,
        name: &str,
        windows_body: String,
        unix_body: String,
    ) -> Vec<String> {
        let dir = root.join(".forgra").join("test-tests");
        fs::create_dir_all(&dir).unwrap();
        if cfg!(windows) {
            let path = dir.join(format!("{name}.cmd"));
            fs::write(&path, format!("@echo off\r\n{windows_body}\r\n")).unwrap();
            vec!["cmd".to_owned(), "/C".to_owned(), path.to_string()]
        } else {
            let path = dir.join(format!("{name}.sh"));
            fs::write(&path, format!("#!/bin/sh\n{unix_body}\n")).unwrap();
            vec!["sh".to_owned(), path.to_string()]
        }
    }

    fn assert_target_clean_and_print_cwd_command(root: &Utf8Path, name: &str) -> Vec<String> {
        write_queue_test_script(
            root,
            name,
            format!(
                "git -C \"{root}\" diff --quiet --exit-code\r\n\
                 if errorlevel 1 exit /b 1\r\n\
                 git -C \"{root}\" diff --cached --quiet --exit-code\r\n\
                 if errorlevel 1 exit /b 1\r\n\
                 git rev-parse --show-toplevel\r\n\
                 exit /b 0"
            ),
            format!(
                "git -C {} diff --quiet --exit-code || exit 1\n\
                 git -C {} diff --cached --quiet --exit-code || exit 1\n\
                 git rev-parse --show-toplevel\n\
                 exit 0",
                sh_quote_path(root),
                sh_quote_path(root)
            ),
        )
    }

    fn print_working_directory_command(root: &Utf8Path, name: &str) -> Vec<String> {
        write_queue_test_script(
            root,
            name,
            "cd\r\nexit /b 0".to_owned(),
            "pwd\nexit 0".to_owned(),
        )
    }

    fn remove_nested_target_once_command(
        root: &Utf8Path,
        name: &str,
        marker: &Utf8Path,
        relative_dir: &str,
        relative_file: &str,
    ) -> Vec<String> {
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        let removed_dir = root.join(relative_dir);
        write_queue_test_script(
            root,
            name,
            format!(
                "if not exist \"{marker}\" (\r\n\
                   git -C \"{root}\" rm -q -- \"{relative_file}\"\r\n\
                   if errorlevel 1 exit /b 1\r\n\
                   git -C \"{root}\" commit -m \"remove nested cwd during check\"\r\n\
                   if errorlevel 1 exit /b 1\r\n\
                   if exist \"{removed_dir}\" rmdir \"{removed_dir}\"\r\n\
                   echo run>\"{marker}\"\r\n\
                 )\r\n\
                 exit /b 0"
            ),
            format!(
                "if [ ! -f {} ]; then\n\
                   git -C {} rm -q -- {} || exit 1\n\
                   git -C {} commit -m 'remove nested cwd during check' || exit 1\n\
                   rmdir {} 2>/dev/null || true\n\
                   printf 'run\\n' > {}\n\
                 fi\n\
                 exit 0",
                sh_quote_path(marker),
                sh_quote_path(root),
                sh_quote_str(relative_file),
                sh_quote_path(root),
                sh_quote_path(&removed_dir),
                sh_quote_path(marker)
            ),
        )
    }

    fn mutate_rehearsal_file_command(
        root: &Utf8Path,
        name: &str,
        path: &str,
        contents: &str,
    ) -> Vec<String> {
        let line = contents.trim_end_matches(['\r', '\n']);
        write_queue_test_script(
            root,
            name,
            format!("echo {line}>\"{path}\"\r\nexit /b 0"),
            format!(
                "printf '%s\\n' {} > {}\nexit 0",
                sh_quote_str(line),
                sh_quote_str(path)
            ),
        )
    }

    fn mutate_target_readme_and_fail_command(
        root: &Utf8Path,
        name: &str,
        contents: &str,
    ) -> Vec<String> {
        let line = contents.trim_end_matches(['\r', '\n']);
        let target_path = root.join("README.md");
        write_queue_test_script(
            root,
            name,
            format!("echo {line}>\"{target_path}\"\r\nexit /b 1"),
            format!(
                "printf '%s\\n' {} > {}\nexit 1",
                sh_quote_str(line),
                sh_quote_path(&target_path)
            ),
        )
    }

    fn git_index_lock_path(root: &Utf8Path) -> Utf8PathBuf {
        let path = crate::git::run_git_at(root, ["rev-parse", "--git-path", "index.lock"])
            .unwrap()
            .trim()
            .to_owned();
        let path = Utf8PathBuf::from(path);
        if path.is_absolute() {
            path
        } else {
            root.join(path)
        }
    }

    fn status_and_index_snapshot(root: &Utf8Path) -> (String, String) {
        (
            GitRepo::require(root).unwrap().status_porcelain().unwrap(),
            crate::git::run_git_at(
                root,
                ["ls-files", "--stage", "--others", "--exclude-standard"],
            )
            .unwrap(),
        )
    }

    fn head_commit_time(root: &Utf8Path) -> OffsetDateTime {
        let timestamp = crate::git::run_git_at(root, ["log", "-1", "--format=%ct", "HEAD"])
            .unwrap()
            .trim()
            .parse::<i64>()
            .unwrap();
        OffsetDateTime::from_unix_timestamp(timestamp).unwrap()
    }

    fn tamper_new_file_patch_index_line(patch: &str) -> String {
        let mut changed = false;
        let lines = patch
            .lines()
            .map(|line| {
                if !changed && line.starts_with("index 000") {
                    changed = true;
                    let suffix = line
                        .split_once("..")
                        .map(|(_, suffix)| suffix)
                        .unwrap_or("1111111");
                    format!(
                        "index 0000000..1111111{}",
                        suffix
                            .split_once(' ')
                            .map(|(_, mode)| format!(" {mode}"))
                            .unwrap_or_default()
                    )
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>();
        assert!(changed, "expected new-file index line in patch");
        let mut tampered = lines.join("\n");
        if patch.ends_with('\n') {
            tampered.push('\n');
        }
        tampered
    }

    fn sh_quote_path(path: &Utf8Path) -> String {
        sh_quote_str(path.as_str())
    }

    fn sh_quote_str(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }

    fn pool_slot_file_paths(worktree: &Utf8Path) -> (Utf8PathBuf, Utf8PathBuf) {
        let slot_id = worktree.file_name().expect("pool slot id");
        let pool_root = worktree.parent().expect("pool root");
        (
            pool_root.join(format!("{slot_id}.json")),
            pool_root.join(format!("{slot_id}.lease")),
        )
    }

    fn pool_slot_json(path: &Utf8Path) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    fn assert_pool_slot_idle(worktree: &Utf8Path) {
        let (metadata_path, lease_path) = pool_slot_file_paths(worktree);
        let metadata = pool_slot_json(&metadata_path);
        assert!(metadata.get("owner").is_none_or(serde_json::Value::is_null));
        assert!(!lease_path.exists());
    }

    fn assert_pool_slot_leased_to(worktree: &Utf8Path, task_id: Uuid, step_id: &str) {
        let expected_task_id = task_id.to_string();
        let (metadata_path, lease_path) = pool_slot_file_paths(worktree);
        let metadata = pool_slot_json(&metadata_path);
        assert_eq!(
            metadata
                .get("owner")
                .and_then(|owner| owner.get("task_id"))
                .and_then(serde_json::Value::as_str),
            Some(expected_task_id.as_str())
        );
        assert_eq!(
            metadata
                .get("owner")
                .and_then(|owner| owner.get("step_id"))
                .and_then(serde_json::Value::as_str),
            Some(step_id)
        );
        let lease = pool_slot_json(&lease_path);
        assert_eq!(
            lease.get("task_id").and_then(serde_json::Value::as_str),
            Some(expected_task_id.as_str())
        );
        assert_eq!(
            lease.get("step_id").and_then(serde_json::Value::as_str),
            Some(step_id)
        );
    }

    fn has_quarantined_file(dir: &Utf8Path, original_name: &str) -> bool {
        let corrupt_dir = dir.join(".corrupt");
        corrupt_dir.exists()
            && fs::read_dir(corrupt_dir).unwrap().any(|entry| {
                entry.unwrap().file_name().to_str().is_some_and(|name| {
                    name.starts_with(&format!("{original_name}.")) && name.ends_with(".corrupt")
                })
            })
    }

    fn fast_text_replacement_patch(root: &Utf8Path, path: &str, contents: &str) -> String {
        let old_contents = fs::read_to_string(root.join(path)).unwrap();
        let old_spec = format!("HEAD:{path}");
        let old_hash = run_git_at(root, ["rev-parse", old_spec.as_str()])
            .unwrap()
            .trim()
            .to_owned();
        let new_hash = git_hash_object(root, contents);
        unified_text_patch(
            path,
            Some((&old_contents, old_hash.as_str())),
            contents,
            &new_hash,
        )
    }

    fn fast_new_file_patch(root: &Utf8Path, path: &str, contents: &str) -> String {
        let new_hash = git_hash_object(root, contents);
        unified_text_patch(path, None, contents, &new_hash)
    }

    fn git_hash_object(root: &Utf8Path, contents: &str) -> String {
        let mut child = Command::new("git")
            .args(["hash-object", "--stdin"])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(contents.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "git hash-object failed:\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn unified_text_patch(
        path: &str,
        old: Option<(&str, &str)>,
        new_contents: &str,
        new_hash: &str,
    ) -> String {
        let mut patch = String::new();
        patch.push_str(&format!("diff --git a/{path} b/{path}\n"));
        match old {
            Some((old_contents, old_hash)) => {
                patch.push_str(&format!("index {old_hash}..{new_hash} 100644\n"));
                patch.push_str(&format!("--- a/{path}\t\n"));
                patch.push_str(&format!("+++ b/{path}\t\n"));
                append_unified_replace_hunk(&mut patch, old_contents, new_contents);
            }
            None => {
                patch.push_str("new file mode 100644\n");
                patch.push_str(&format!(
                    "index {}..{new_hash}\n",
                    "0".repeat(new_hash.len())
                ));
                patch.push_str("--- /dev/null\n");
                patch.push_str(&format!("+++ b/{path}\t\n"));
                append_unified_new_file_hunk(&mut patch, new_contents);
            }
        }
        patch
    }

    fn append_unified_replace_hunk(patch: &mut String, old_contents: &str, new_contents: &str) {
        let old_lines = patch_lines(old_contents);
        let new_lines = patch_lines(new_contents);
        patch.push_str(&format!(
            "@@ -{} +{} @@\n",
            hunk_range(1, old_lines.len()),
            hunk_range(1, new_lines.len())
        ));
        for line in old_lines {
            patch.push('-');
            patch.push_str(&line);
            patch.push('\n');
        }
        for line in new_lines {
            patch.push('+');
            patch.push_str(&line);
            patch.push('\n');
        }
    }

    fn append_unified_new_file_hunk(patch: &mut String, new_contents: &str) {
        let new_lines = patch_lines(new_contents);
        patch.push_str(&format!("@@ -0,0 +{} @@\n", hunk_range(1, new_lines.len())));
        for line in new_lines {
            patch.push('+');
            patch.push_str(&line);
            patch.push('\n');
        }
    }

    fn patch_lines(contents: &str) -> Vec<String> {
        contents
            .split_terminator('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
            .collect()
    }

    fn hunk_range(start: usize, count: usize) -> String {
        if count == 1 {
            start.to_string()
        } else {
            format!("{start},{count}")
        }
    }

    fn completed_workflow_apply_fixture(
        root: &Utf8Path,
        readme_contents: &str,
    ) -> (ArtifactStore, TaskMetadata) {
        let repo = GitRepo::require(root).unwrap();
        let graph = WorkflowGraph::builder()
            .steps([
                Step::harness::<ImplementationResult>(
                    "implement",
                    HarnessKind::FakeCodex,
                    "implement",
                    Vec::new(),
                    StepMode::Mutating,
                    Duration::from_secs(1),
                    PermissionPosture::WorkspaceWrite,
                )
                .unwrap(),
                Step::tool::<RunTestsResult>(
                    "tests",
                    ToolSpec::RunTests { commands: vec![] },
                    vec!["implement".to_owned()],
                    StepMode::ReadOnly,
                )
                .unwrap(),
                Step::git_tool(
                    "git",
                    "tests",
                    vec![],
                    "workflow.plan_implement_review.git",
                    vec!["implement".to_owned(), "tests".to_owned()],
                    Duration::from_secs(1),
                )
                .unwrap(),
            ])
            .final_step("git")
            .build()
            .unwrap();
        let mut metadata =
            TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        metadata.set_test_graph(graph.clone());
        metadata.steps = graph
            .steps()
            .iter()
            .map(crate::artifacts::StepTaskMetadata::pending)
            .collect();
        for step in &mut metadata.steps {
            step.status = crate::artifacts::StepStatus::Completed;
            step.attempts = 1;
        }
        let worktree = repo.create_worktree(metadata.id, "implement").unwrap();
        fs::write(worktree.join("README.md"), readme_contents).unwrap();
        let patch = GitRepo::diff_binary(&worktree).unwrap();
        let store = ArtifactStore::create(root, &metadata).unwrap();
        let patch_rel = store.write_patch_artifacts("git", &patch).unwrap();
        metadata.step_mut("implement").unwrap().worktree = Some(worktree);
        metadata.step_mut("git").unwrap().patch = patch_rel;
        store.replace_metadata(&metadata).unwrap();
        (store, metadata)
    }

    fn completed_task_delivery_fixture(
        root: &Utf8Path,
        readme_contents: &str,
    ) -> (ArtifactStore, TaskMetadata) {
        completed_task_delivery_path_fixture(root, "README.md", readme_contents)
    }

    fn completed_task_delivery_path_fixture(
        root: &Utf8Path,
        path: &str,
        contents: &str,
    ) -> (ArtifactStore, TaskMetadata) {
        GitRepo::require(root)
            .unwrap()
            .ensure_forgra_excluded()
            .unwrap();
        let mut metadata =
            TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        let patch = if root.join(path).is_file() {
            fast_text_replacement_patch(root, path, contents)
        } else {
            fast_new_file_patch(root, path, contents)
        };
        let store = ArtifactStore::create(root, &metadata).unwrap();
        let patch_rel = store.write_patch_artifacts("implement", &patch).unwrap();
        metadata.steps = vec![crate::artifacts::StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
            status: crate::artifacts::StepStatus::Completed,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: patch_rel,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        }];
        store.replace_metadata(&metadata).unwrap();
        (store, metadata)
    }

    fn completed_task_delivery_new_file_fixture(
        root: &Utf8Path,
        path: &str,
        contents: &str,
    ) -> (ArtifactStore, TaskMetadata) {
        GitRepo::require(root)
            .unwrap()
            .ensure_forgra_excluded()
            .unwrap();
        let mut metadata =
            TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        let patch = fast_new_file_patch(root, path, contents);
        let store = ArtifactStore::create(root, &metadata).unwrap();
        let patch_rel = store.write_patch_artifacts("implement", &patch).unwrap();
        metadata.steps = vec![crate::artifacts::StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
            status: crate::artifacts::StepStatus::Completed,
            attempts: 1,
            worktree: None,
            artifact: None,
            patch: patch_rel,
            pending_question: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        }];
        store.replace_metadata(&metadata).unwrap();
        (store, metadata)
    }

    fn completed_delivery_reconciliation_fixture(
        root: &Utf8Path,
        status: TaskStatus,
    ) -> (ArtifactStore, TaskMetadata) {
        let (store, mut metadata) = completed_task_delivery_fixture(root, "reconciled\n");
        metadata.status = status;
        metadata.git_commit = None;
        metadata.pull_request = None;
        store.replace_metadata(&metadata).unwrap();
        (store, metadata)
    }

    #[test]
    fn running_items_recover_as_interrupted() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root);
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "test".to_owned(),
            },
        );
        item.status = QueueItemStatus::Running;
        store.write_item(&item).unwrap();

        assert_eq!(store.recover_interrupted().unwrap(), 1);
        let recovered = store.read_item(item.id).unwrap();
        assert_eq!(recovered.status, QueueItemStatus::Interrupted);
    }

    #[test]
    fn corrupt_queue_item_is_quarantined_by_listing() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root);
        let good = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "good".to_owned(),
            },
        );
        store.write_item(&good).unwrap();
        let corrupt_id = Uuid::new_v4();
        fs::write(store.item_path(corrupt_id), "{").unwrap();

        assert!(store.read_item(corrupt_id).is_err());
        let items = store.list_items().unwrap();

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, good.id);
        assert!(has_quarantined_file(
            &store.items_dir(),
            &format!("{corrupt_id}.json")
        ));
    }

    #[tokio::test]
    async fn unsupported_started_replay_cannot_recover_or_change_checkout() {
        let (_temp, root) = temp_git_repo();
        let (store, metadata) = completed_workflow_apply_fixture(&root, "incomplete replay\n");
        let (queue, id, _) = persist_dirty_started_replay_queue_item(
            &root,
            &store,
            &metadata,
            "Incomplete replay",
            None,
        );
        let path = queue.item_path(id);
        let item: serde_json::Value = read_json(&path).unwrap();
        let repo = GitRepo::require(&root).unwrap();
        let head = repo.head_sha().unwrap();
        let snapshot = status_and_index_snapshot(&root);
        for field in ["target_head_ref", "base_head", "rehearsed_patch_path"] {
            let mut value = item.clone();
            value["task_delivery_rehearsal"]
                .as_object_mut()
                .unwrap()
                .remove(field)
                .unwrap();
            write_json(&path, &value).unwrap();
            let bytes = fs::read(&path).unwrap();
            let error = queue.read_item(id).unwrap_err();
            assert!(error.is::<crate::artifacts::UnsupportedRecord>());
            assert!(error.to_string().contains(field));
            assert!(queue.recover_interrupted().is_err());
            assert!(
                QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
                    .drain()
                    .await
                    .is_err()
            );
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(repo.head_sha().unwrap(), head);
            assert_eq!(status_and_index_snapshot(&root), snapshot);
        }
    }

    #[tokio::test]
    async fn obsolete_delivery_selector_pauses_queue_before_git() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let task_id = Uuid::new_v4();
        assert!(enqueue_task_commit(&root, task_id, "checks").is_err());
        assert!(store.list_items().unwrap().is_empty());
        let item = QueueItem::new(
            QueueItemKind::TaskDelivery {
                task_id,
                step: "final".into(),
                destination: QueueTaskDeliveryDestination::current_branch_default_push(),
            },
            QueueItemSource::Task { task_id },
        );
        store.write_item(&item).unwrap();
        let path = store.item_path(item.id);
        let mut value: serde_json::Value = read_json(&path).unwrap();
        value["kind"]["step"] = json!("checks");
        write_json(&path, &value).unwrap();
        let bytes = fs::read(&path).unwrap();
        let error = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap_err();
        assert!(error.to_string().contains("checks"));
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    #[tokio::test]
    async fn queued_git_commit_retry_validates_settings_before_staging_or_git() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let mut item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["branch".into(), "unexpected".into()],
                queue_commit: true,
                stage_all: true,
            },
            QueueItemSource::User {
                label: "retry".into(),
            },
        );
        item.status = QueueItemStatus::Failed;
        store.write_item(&item).unwrap();
        store.retry_item(item.id).unwrap();
        write_json(
            crate::artifacts::forgra_root(&root).join("config.json"),
            &json!({"queue":{"checks":[]}}),
        )
        .unwrap();
        fs::write(root.join("example.txt"), "unstaged").unwrap();
        let before = status_and_index_snapshot(&root);
        let error = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("checks"));
        assert_eq!(status_and_index_snapshot(&root), before);
        assert!(!root.join(".git/refs/heads/unexpected").exists());
        assert_eq!(
            store.read_item(item.id).unwrap().status,
            QueueItemStatus::Pending
        );
    }

    #[tokio::test]
    async fn unsupported_item_prevents_recovery_and_git_without_hiding_valid_items() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let pending_item = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["branch".into(), "unexpected".into()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "pending".into(),
            },
        );
        store.write_item(&pending_item).unwrap();
        let pending = pending_item.id;
        let invalid = enqueue_git_command(&root, vec!["status".into()], false).unwrap();
        let path = store.item_path(invalid);
        let item = store.read_item(invalid).unwrap();
        let mut value: serde_json::Value = read_json(&path).unwrap();
        value["kind"]["unknown"] = json!(true);
        write_json(&path, &value).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(
            store
                .read_item(invalid)
                .unwrap_err()
                .is::<crate::artifacts::UnsupportedRecord>()
        );
        assert!(store.write_item(&item).is_err());
        assert!(store.recover_interrupted().is_err());
        let error = QueueExecutor::new(root.clone(), HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains(path.as_str()));
        let items = store.list_items().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, pending);
        assert_eq!(items[0].status, QueueItemStatus::Pending);
        assert!(!root.join(".git/refs/heads/unexpected").exists());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[tokio::test]
    async fn drain_stops_when_queue_item_corruption_is_quarantined() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root.clone());
        let pending = QueueItem::new(
            QueueItemKind::GitCommand {
                args: vec!["status".to_owned()],
                queue_commit: false,
                stage_all: false,
            },
            QueueItemSource::User {
                label: "pending".to_owned(),
            },
        );
        store.write_item(&pending).unwrap();
        let corrupt_id = Uuid::new_v4();
        fs::write(store.item_path(corrupt_id), "{").unwrap();

        let error = QueueExecutor::new(root, HarnessAdapterMap::new())
            .drain()
            .await
            .unwrap_err();

        assert!(format!("{error:#}").contains("corrupt queue item"));
        assert_eq!(
            store.read_item(pending.id).unwrap().status,
            QueueItemStatus::Pending
        );
        assert!(has_quarantined_file(
            &store.items_dir(),
            &format!("{corrupt_id}.json")
        ));
    }

    #[test]
    fn corrupt_queue_state_returns_default_and_quarantines_file() {
        let (_temp, root) = temp_git_repo();
        let store = QueueStore::new(root);
        fs::create_dir_all(store.root()).unwrap();
        fs::write(store.state_path(), "{").unwrap();

        let state = store.read_state().unwrap();

        assert_eq!(state, QueueState::default());
        assert!(!store.state_path().exists());
        assert!(has_quarantined_file(&store.root(), "state.json"));
    }
}
