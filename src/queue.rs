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
    TaskGitHubIssueClosure, TaskKind, TaskMetadata, TaskPullRequest, TaskStatus, forgra_root,
    quarantine_corrupt_json, read_execution_task_metadata_or_quarantine, read_json,
    remove_file_if_exists, task_metadata_path, tasks_root, utf8_path_buf, write_atomic_bytes,
    write_json,
};
use crate::codex_process_pool::CodexProcessPool;
use crate::conflict_resolution_prompt::{
    ConflictResolutionPromptInput, ConflictTaskContext, conflict_resolution_prompt_values,
    task_conflict_context,
};
use crate::connectors::{
    CodeHostClosedIssueLink, CodeHostProvider, ConnectorConfig, DEFAULT_GITHUB_CONNECTOR_ID,
    TrackerItemSource, TrackerProvider, default_code_host, load_connector_config,
    remove_backlog_items_for_closed_github_issue, tracker_branch_name_for_task,
    tracker_pr_body_with_github_closing_issue, update_connector_state,
};
use crate::git::{
    GitCommandOutput, GitRepo, GitStatusEntry, ReplayPatch, existing_task_process_cwd,
    is_blank_patch, mirrored_task_process_cwd, run_git_at, run_git_bytes_at, run_git_checked_at,
    run_git_raw_at,
};
use crate::github::{
    GitHubPrMode, GitHubRepo, GitHubTaskSource, SharedGitHubApi, UpsertGitHubPullRequest,
    create_or_update_pull_request, format_direct_push_close_comment, infer_repo_from_origin,
    parse_github_issue_url, parse_github_remote_url, real_github_api,
};
use crate::harness_adapters::{
    HarnessAdapterMap, HarnessExecution, HarnessExecutionControl, HarnessExecutionOutput,
    HarnessExecutionWorkspace, HarnessRequest, HarnessUserQuestion,
};
use crate::harness_catalog::{HarnessCatalog, load_tui_model_catalog};
use crate::harness_config::{
    ForgraConfig, HarnessProfile, effective_profile_for_role, load_validated_forgra_config,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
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
    PreviewingUi,
    UploadingUiPreview,
    Tests,
    Committing,
    ClosingIssue,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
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

#[derive(Debug, Clone)]
struct GitHubIssueCloseTarget {
    connector_id: String,
    repo: GitHubRepo,
    issue_id: Option<u64>,
    issue_number: u64,
    issue_url: String,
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
    pub muse_request: Option<String>,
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

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuePriorityGroup {
    pub id: Uuid,
    pub sequence: u64,
    pub episode_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_sync_id: Option<Uuid>,
    pub git_command_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuePriorityEpisode {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bypassed_item_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retried_item_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub suspended_for_confirmation: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueState {
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub priority_groups: Vec<QueuePriorityGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_episode: Option<QueuePriorityEpisode>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub next_priority_sequence: u64,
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

type QueueItemFileStamp = (u64, Option<std::time::SystemTime>);

fn queue_item_file_stamp(path: &Utf8Path) -> Option<QueueItemFileStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()))
}

fn queue_item_validation_cache()
-> &'static std::sync::Mutex<std::collections::HashMap<Utf8PathBuf, QueueItemFileStamp>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<Utf8PathBuf, QueueItemFileStamp>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn remember_queue_item_file_stamp(path: &Utf8Path) {
    if let Some(stamp) = queue_item_file_stamp(path) {
        let mut cache = queue_item_validation_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.len() >= 2048 {
            cache.clear();
        }
        cache.insert(path.to_owned(), stamp);
    }
}

fn queue_item_file_stamp_is_cached(path: &Utf8Path, stamp: Option<&QueueItemFileStamp>) -> bool {
    let Some(stamp) = stamp else {
        return false;
    };
    queue_item_validation_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(path)
        == Some(stamp)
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
        Ok(self.list_items_with_quarantine(None)?.items)
    }

    pub(crate) fn list_items_with_state(&self) -> Result<(QueueState, Vec<QueueItem>)> {
        let state = self.read_state().unwrap_or_default();
        let items = self.list_items_with_quarantine(Some(&state))?.items;
        Ok((state, items))
    }

    pub(crate) fn list_items_for_cli(&self) -> Result<Vec<QueueItem>> {
        let scan = self.list_items_with_quarantine(None)?;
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
        let scan = self.list_items_with_quarantine(None)?;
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

    fn list_items_with_quarantine(
        &self,
        loaded_state: Option<&QueueState>,
    ) -> Result<QueueItemScan> {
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
        let items = if let Some(state) = loaded_state {
            order_queue_items_with_groups(items, &state.priority_groups)
        } else {
            let priority_groups = self.read_state()?.priority_groups;
            order_queue_items_with_groups(items, &priority_groups)
        };
        Ok(QueueItemScan {
            unsupported,
            items,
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
        let muse = self.logs_dir().join(format!("{}-muse.json", item.id));
        if let Some(token) = item
            .conflict_resolution
            .as_ref()
            .and_then(|c| c.muse_request.as_deref())
        {
            crate::muse::Recovery::validate_queue(&muse, token)?;
        } else if muse.try_exists()? {
            crate::muse::Recovery::validate(&muse)?;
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
        remember_queue_item_file_stamp(path);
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
        let path = self.item_path(item.id);
        if path.try_exists()? {
            let stamp = queue_item_file_stamp(&path);
            let validated = queue_item_file_stamp_is_cached(&path, stamp.as_ref());
            if !validated || item.prompt_snapshot.is_none() {
                item.prompt_snapshot = self.read_item(item.id)?.prompt_snapshot;
            }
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
        write_json(self.item_path(item.id), &item)?;
        remember_queue_item_file_stamp(&self.item_path(item.id));
        Ok(())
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

    fn write_queue_state(&self, state: &QueueState) -> Result<()> {
        write_json(self.state_path(), state)
    }

    fn mutate_queue_state(&self, update: impl FnOnce(&mut QueueState) -> Result<()>) -> Result<()> {
        self.ensure()?;
        let _lock = self.acquire_task_delivery_enqueue_lock()?;
        let mut state = self.read_state()?;
        update(&mut state)?;
        self.write_queue_state(&state)
    }

    pub fn has_eligible_queue_work(&self) -> bool {
        let (Ok(items), Ok(state)) = (self.list_items(), self.read_state()) else {
            return false;
        };
        queue_work_eligible(&items, &state)
    }

    fn close_priority_episode(&self) -> Result<()> {
        self.mutate_queue_state(|state| {
            state.priority_episode = None;
            Ok(())
        })
    }

    fn close_priority_episode_if_idle(&self) -> Result<()> {
        self.mutate_queue_state(|state| {
            if state.priority_episode.is_none() {
                return Ok(());
            }
            let items = self.list_items_for_drain()?;
            if matches!(queue_selection(&items, state), QueueSelection::Empty) {
                state.priority_episode = None;
            }
            Ok(())
        })
    }

    fn reconcile_priority_episode(&self) -> Result<()> {
        self.mutate_queue_state(|state| {
            if state.priority_episode.is_none() {
                return Ok(());
            }
            let items = self.list_items_for_drain()?;
            if priority_episode_needs_close(&items, state) {
                state.priority_episode = None;
            }
            Ok(())
        })
    }

    fn close_priority_episode_if_retried(&self, item_id: Uuid) -> Result<()> {
        self.mutate_queue_state(|state| {
            if let Some(episode) = &state.priority_episode
                && episode.retried_item_ids.contains(&item_id)
            {
                state.priority_episode = None;
            }
            Ok(())
        })
    }

    fn retry_priority_obligation(&self, item_id: Uuid) -> Result<Option<QueueItem>> {
        self.ensure()?;
        let _enqueue_lock = self.acquire_task_delivery_enqueue_lock()?;
        let mut state = self.read_state()?;
        let Some(episode) = state.priority_episode.as_ref() else {
            return Ok(None);
        };
        if !episode.bypassed_item_ids.contains(&item_id)
            || episode.retried_item_ids.contains(&item_id)
        {
            return Ok(None);
        }
        let still_blocked = match self.read_item(item_id) {
            Ok(item) => item.status == QueueItemStatus::Blocked,
            Err(_) => false,
        };
        let Some(episode) = state.priority_episode.as_mut() else {
            return Ok(None);
        };
        episode.bypassed_item_ids.retain(|id| *id != item_id);
        if !still_blocked {
            // An item that is no longer blocked is skipped without consuming its episode retry.
            self.write_queue_state(&state)?;
            return Ok(None);
        }
        if !episode.retried_item_ids.contains(&item_id) {
            episode.retried_item_ids.push(item_id);
        }
        // Persist the consumed obligation before retrying the item so a crash cannot
        // make the same episode retry it twice.
        self.write_queue_state(&state)?;
        let item = self.retry_item_locked(item_id)?;
        Ok(Some(item))
    }

    fn update_priority_episode_after_item(
        &self,
        item_id: Uuid,
        status: QueueItemStatus,
    ) -> Result<()> {
        self.mutate_queue_state(|state| {
            if !item_is_priority_member(&state.priority_groups, item_id) {
                return Ok(());
            }
            match status {
                QueueItemStatus::ConfirmationRequired => {
                    if let Some(group_id) =
                        priority_member_group(&state.priority_groups, item_id).map(|group| group.id)
                    {
                        associate_priority_group_with_active_episode(state, group_id);
                    }
                    state
                        .priority_episode
                        .as_mut()
                        .expect("priority episode associated")
                        .suspended_for_confirmation = true;
                }
                QueueItemStatus::Succeeded | QueueItemStatus::Reworked => {
                    if state.priority_episode.is_some() {
                        let items = self.list_items_for_drain()?;
                        let suspended = priority_episode_suspended(&items, &state.priority_groups);
                        if let Some(episode) = &mut state.priority_episode {
                            episode.suspended_for_confirmation = suspended;
                        }
                    }
                }
                _ => {
                    state.priority_episode = None;
                }
            }
            Ok(())
        })
    }

    // Callers hold the enqueue lock.
    fn sync_priority_episode_after_retry_locked(&self, item_id: Uuid) -> Result<()> {
        let mut state = self.read_state()?;
        let Some(episode) = &mut state.priority_episode else {
            return Ok(());
        };
        let mut changed = false;
        if episode.bypassed_item_ids.contains(&item_id) {
            episode.bypassed_item_ids.retain(|id| *id != item_id);
            if !episode.retried_item_ids.contains(&item_id) {
                episode.retried_item_ids.push(item_id);
            }
            changed = true;
        }
        if item_is_priority_member(&state.priority_groups, item_id) {
            let suspended = {
                let items = self.list_items_for_drain()?;
                priority_episode_suspended(&items, &state.priority_groups)
            };
            if episode.suspended_for_confirmation != suspended {
                episode.suspended_for_confirmation = suspended;
                changed = true;
            }
        }
        if changed {
            self.write_queue_state(&state)?;
        }
        Ok(())
    }

    // Callers hold the enqueue lock.
    fn sync_priority_episode_after_confirm_locked(&self, item_id: Uuid) -> Result<()> {
        let mut state = self.read_state()?;
        if !item_is_priority_member(&state.priority_groups, item_id)
            || state.priority_episode.is_none()
        {
            return Ok(());
        }
        let items = self.list_items_for_drain()?;
        let suspended = priority_episode_suspended(&items, &state.priority_groups);
        if let Some(episode) = &mut state.priority_episode {
            episode.suspended_for_confirmation = suspended;
        }
        self.write_queue_state(&state)
    }

    // Callers hold the enqueue lock.
    fn close_priority_episode_locked(&self, item_id: Uuid) -> Result<()> {
        let mut state = self.read_state()?;
        let (is_member, was_bypassed, belongs_to_episode) = {
            let Some(episode) = state.priority_episode.as_ref() else {
                return Ok(());
            };
            let is_member = item_is_priority_member(&state.priority_groups, item_id);
            let group_id =
                priority_member_group(&state.priority_groups, item_id).map(|group| group.id);
            (
                is_member,
                episode.bypassed_item_ids.contains(&item_id),
                group_id.is_some_and(|group_id| episode.group_ids.contains(&group_id))
                    || episode.retried_item_ids.contains(&item_id),
            )
        };
        if was_bypassed {
            // Cancelling an already bypassed target resolves that obligation without
            // consuming an episode retry or discarding the rest of the episode.
            if let Some(episode) = state.priority_episode.as_mut() {
                episode.bypassed_item_ids.retain(|id| *id != item_id);
            }
            self.write_queue_state(&state)?;
            return Ok(());
        }
        if is_member && belongs_to_episode {
            state.priority_episode = None;
            self.write_queue_state(&state)?;
        }
        Ok(())
    }

    pub fn set_paused(&self, paused: bool) -> Result<QueueState> {
        self.ensure()?;
        self.mutate_queue_state(|state| {
            state.paused = paused;
            Ok(())
        })?;
        self.read_state()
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
        let state = self.read_state()?;
        let priority_groups = state.priority_groups;
        let episode_retried_ids = state
            .priority_episode
            .map(|episode| episode.retried_item_ids)
            .unwrap_or_default();
        let mut count = 0;
        let mut interrupted_priority_episode = false;
        for mut item in self.list_items_for_drain()? {
            if item.status == QueueItemStatus::Running {
                if item_is_priority_member(&priority_groups, item.id)
                    || episode_retried_ids.contains(&item.id)
                {
                    interrupted_priority_episode = true;
                }
                item.mark_interrupted();
                self.write_item(&item)?;
                count += 1;
            } else if item.status.drain_state() == QueueDrainState::Completed {
                self.cleanup_conflict_resolution_lease(&mut item, false)?;
            }
        }
        if interrupted_priority_episode {
            self.close_priority_episode()?;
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
        self.ensure()?;
        let _enqueue_lock = self.acquire_task_delivery_enqueue_lock()?;
        self.retry_item_locked(id)
    }

    // Callers hold the enqueue lock.
    fn retry_item_locked(&self, id: Uuid) -> Result<QueueItem> {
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
        let had_muse_request = item
            .conflict_resolution
            .as_ref()
            .is_some_and(|conflict| conflict.muse_request.is_some());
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
        if let Some(conflict) = item.conflict_resolution.as_mut()
            && conflict.muse_request.take().is_some()
        {
            conflict.pending_question = None;
            conflict.question_answer = None;
        }
        if had_muse_request {
            // Detach the old token while its sidecar still validates. Keep the
            // item blocked until the old decision has been archived.
            let mut paused = item.clone();
            paused.mark_finished(QueueItemStatus::Conflict);
            paused.phase = QueuePhase::ResolvingConflicts;
            self.persist_item(&paused)?;
        }
        crate::muse::Recovery::retry(&self.logs_dir().join(format!("{id}-muse.json")))?;
        crate::harness_adapters::AcpRecovery::retry_queue(
            &self.logs_dir().join(format!("{id}-acp.json")),
        )?;
        self.write_item(&item)?;
        self.sync_priority_episode_after_retry_locked(id)?;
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
        let dependent_git_ids = self
            .read_state()?
            .priority_groups
            .into_iter()
            .filter(|group| group.remote_sync_id == Some(id))
            .map(|group| group.git_command_id)
            .collect::<Vec<_>>();
        for dependent_id in &dependent_git_ids {
            if let Ok(dependent) = self.read_item(*dependent_id)
                && dependent.status == QueueItemStatus::Running
            {
                bail!("cannot cancel a remote sync whose paired git command is running");
            }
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
        self.close_priority_episode_locked(id)?;
        let priority_prerequisites = self
            .read_state()?
            .priority_groups
            .into_iter()
            .filter(|group| group.git_command_id == id)
            .filter_map(|group| group.remote_sync_id)
            .collect::<Vec<_>>();
        for paired_id in priority_prerequisites.into_iter().chain(dependent_git_ids) {
            let Ok(mut paired) = self.read_item(paired_id) else {
                continue;
            };
            if paired.status == QueueItemStatus::Running
                || paired.status == QueueItemStatus::Cancelled
                || paired.status.drain_state() == QueueDrainState::Completed
            {
                continue;
            }
            self.cleanup_conflict_resolution_lease(&mut paired, false)?;
            paired.cancelled_by_user = true;
            paired.mark_cancelled();
            self.write_item(&paired)?;
            self.close_priority_episode_locked(paired_id)?;
            self.append_log(paired_id, "cancelled")?;
        }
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
        self.sync_priority_episode_after_confirm_locked(id)?;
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
        let muse = self.logs_dir().join(format!("{id}-muse.json"));
        let answer = if conflict.muse_request.is_some() {
            let value = serde_json::from_str(answer)
                .context("Muse requires a structured answer with museRequest and index")?;
            crate::muse::Recovery::answer(&muse, &question, &value)?;
            "Muse decision recorded"
        } else {
            answer
        };
        crate::harness_adapters::AcpRecovery::record_queue_answer(
            &self.logs_dir().join(format!("{id}-acp.json")),
            &question,
            answer,
        )?;
        let mut preserved_rehearsal = None;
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
            preserved_rehearsal = item.task_delivery_rehearsal.take().map(|mut rehearsal| {
                rehearsal.failure_reason = None;
                rehearsal.rehearsed_patch_path = None;
                rehearsal.target_replay_started = false;
                rehearsal
            });
            item.reset_to_pending();
        }
        if preserved_rehearsal.is_some() {
            item.task_delivery_rehearsal = preserved_rehearsal;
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

    fn cleanup_completed_rehearsal_leases_from(&self, items: &[QueueItem]) -> Result<()> {
        if !crate::git::worktree_pool_has_any_lease(&self.base)? {
            return Ok(());
        }
        let owners = items
            .iter()
            .filter(|item| item.status.drain_state() == QueueDrainState::Completed)
            .filter_map(|item| match &item.kind {
                QueueItemKind::TaskDelivery { task_id, .. } => {
                    Some((*task_id, queue_resolver_pool_step_id(item.id)))
                }
                _ => None,
            })
            .collect::<std::collections::HashSet<_>>();
        if owners.is_empty() {
            return Ok(());
        }
        let repo = GitRepo::require(&self.base)?;
        repo.release_pooled_worktrees_for_owners(&owners)?;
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

fn priority_group_stage(group: &QueuePriorityGroup, item_id: Uuid) -> Option<u8> {
    if group.remote_sync_id == Some(item_id) {
        Some(0)
    } else if group.git_command_id == item_id {
        Some(1)
    } else {
        None
    }
}

fn priority_member_group(
    groups: &[QueuePriorityGroup],
    item_id: Uuid,
) -> Option<&QueuePriorityGroup> {
    groups
        .iter()
        .find(|group| priority_group_stage(group, item_id).is_some())
}

fn priority_group_is_active(group: &QueuePriorityGroup, items: &[QueueItem]) -> bool {
    // A cancelled or completed command retires the whole group even if a
    // prerequisite was left behind; completed groups return to ordinary order.
    items
        .iter()
        .find(|item| item.id == group.git_command_id)
        .is_some_and(|item| item.status.drain_state() != QueueDrainState::Completed)
}

fn active_priority_groups<'a>(
    items: &[QueueItem],
    groups: &'a [QueuePriorityGroup],
) -> Vec<&'a QueuePriorityGroup> {
    let mut active: Vec<&QueuePriorityGroup> = groups
        .iter()
        .filter(|group| priority_group_is_active(group, items))
        .collect();
    active.sort_by_key(|group| (group.sequence, group.id));
    active
}

fn order_queue_items_with_groups(
    items: Vec<QueueItem>,
    groups: &[QueuePriorityGroup],
) -> Vec<QueueItem> {
    if groups.is_empty() {
        return order_ordinary_queue_items(items);
    }
    let active = active_priority_groups(&items, groups);
    if active.is_empty() {
        return order_ordinary_queue_items(items);
    }
    let mut priority_items: Vec<(u64, u8, QueueItem)> = Vec::new();
    let mut ordinary_items: Vec<QueueItem> = Vec::new();
    for item in items {
        let active_member = item.status.drain_state() != QueueDrainState::Completed;
        match active_member
            .then(|| {
                active.iter().find_map(|group| {
                    priority_group_stage(group, item.id).map(|stage| (group.sequence, stage))
                })
            })
            .flatten()
        {
            Some((sequence, stage)) => priority_items.push((sequence, stage, item)),
            None => ordinary_items.push(item),
        }
    }
    priority_items.sort_by_key(|item| (item.0, item.1));
    let mut ordered: Vec<QueueItem> = priority_items
        .into_iter()
        .map(|(_, _, item)| item)
        .collect();
    ordered.extend(order_ordinary_queue_items(ordinary_items));
    ordered
}

fn order_ordinary_queue_items(mut items: Vec<QueueItem>) -> Vec<QueueItem> {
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

fn reconcile_pending_task_delivery_entry(
    base: &Utf8Path,
    metadata: &mut TaskMetadata,
    queue_items: &[QueueItem],
    report: &mut TaskDeliveryReconciliationReport,
    refresh_metadata: bool,
) -> Result<()> {
    crate::checkout_gate::reconcile(base, metadata, queue_items)?;
    if metadata.status != TaskStatus::CompletedPendingDelivery || metadata.parent_subtask.is_some()
    {
        return Ok(());
    }
    let store = ArtifactStore::open(base, metadata.id)?;
    if crate::checkout_gate::cancelled(base, metadata)? {
        return Ok(());
    }
    let has_patch = crate::checkout_gate::has_patch(&store)?;
    let state =
        crate::task_delivery::classify_task_delivery_for_parts(metadata, has_patch, queue_items);
    let counts_prior_delivery = !matches!(state, TaskDeliveryState::NotRequired);
    match state {
        TaskDeliveryState::Delivered { .. }
        | TaskDeliveryState::InFlight { .. }
        | TaskDeliveryState::Blocked { .. }
        | TaskDeliveryState::NotRequired => {
            let updated = store.complete_pending_delivery()?;
            if !counts_prior_delivery && updated.status == TaskStatus::Completed {
                crate::checkout_gate::finish(base, &updated, false)?;
            }
            *metadata = updated;
            report.marked_completed += 1;
            if counts_prior_delivery {
                report.skipped_prior_delivery += 1;
            }
        }
        TaskDeliveryState::Ready => {
            reconcile_one_pending_delivery(base, &store, metadata.clone(), report)?;
            if refresh_metadata && let Ok(updated) = store.read_metadata() {
                *metadata = updated;
            }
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
    Ok(())
}

pub(crate) fn reconcile_pending_task_deliveries_from_tasks(
    base: &Utf8Path,
    tasks: &mut [(Utf8PathBuf, TaskMetadata)],
) -> Result<TaskDeliveryReconciliationReport> {
    let mut report = TaskDeliveryReconciliationReport::default();
    if tasks.is_empty() {
        return Ok(report);
    }
    let queue_store = QueueStore::new(base.to_path_buf());
    let queue_items = queue_store.list_items_for_drain()?;
    for (_, metadata) in tasks.iter_mut() {
        reconcile_pending_task_delivery_entry(base, metadata, &queue_items, &mut report, true)?;
    }
    Ok(report)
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
        reconcile_pending_task_delivery_entry(
            base,
            &mut metadata,
            &queue_items,
            &mut report,
            false,
        )?;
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
    let destination =
        if let Some(delivery) = metadata.git_delivery.map(TaskDeliveryOptions::normalized) {
            QueueTaskDeliveryDestination::from_task_delivery_options(delivery)
        } else if metadata.tracker_source().is_some()
            && let Some(code_host) = default_code_host(base)?
            && code_host.config.pr_mode == GitHubPrMode::PullRequest
        {
            QueueTaskDeliveryDestination::PullRequest {
                branch: None,
                base_branch: code_host.config.base_branch,
            }
        } else {
            QueueTaskDeliveryDestination::current_branch_default_push()
        };
    enqueue_task_delivery(
        base,
        metadata.id,
        step.into(),
        destination,
        metadata.status == TaskStatus::CompletedPendingDelivery,
    )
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
    if let Some(g) = metadata.plan_group() {
        let r = g
            .integration
            .as_ref()
            .context("Missing verified integration")?;
        anyhow::ensure!(
            g.phase == crate::artifacts::GroupPhase::Verified
                && !r.empty
                && r.id == metadata.id
                && r.digest == crate::hashing::sha256_hex(&std::fs::read(patch)?),
            "Integration patch is not verified"
        );
    }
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
    Ok(warnings)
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
    if git_command_needs_remote_sync(&args, queue_commit) {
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

pub fn enqueue_priority_git_command(
    base: &Utf8Path,
    args: Vec<String>,
    queue_commit: bool,
) -> Result<Uuid> {
    enqueue_priority_git_command_with_stage_all(base, args, queue_commit, false)
}

pub fn enqueue_priority_git_command_with_stage_all(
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
    let needs_sync = git_command_needs_remote_sync(&args, queue_commit);
    let sync_reason = format!("before git {}", redacted_command_line(&args));
    let _lock = store.acquire_task_delivery_enqueue_lock()?;
    let mut state = store.read_state()?;
    let sequence = state
        .priority_groups
        .iter()
        .map(|group| group.sequence)
        .max()
        .unwrap_or(0)
        .max(state.next_priority_sequence)
        + 1;
    let episode_id = ensure_priority_episode(&mut state).id;
    let group_id = Uuid::new_v4();
    let git_command_id = Uuid::new_v4();
    let remote_sync_id = needs_sync.then(Uuid::new_v4);
    state.priority_groups.push(QueuePriorityGroup {
        id: group_id,
        sequence,
        episode_id,
        remote_sync_id,
        git_command_id,
    });
    state.next_priority_sequence = sequence;
    associate_priority_group_with_active_episode(&mut state, group_id);
    // Persist the group definition before either member becomes runnable,
    // so a crash cannot leave a command without its prerequisite.
    store.write_queue_state(&state)?;
    if let Some(sync_id) = remote_sync_id {
        let mut sync_item = QueueItem::new(
            QueueItemKind::RemoteSync {
                reason: sync_reason,
                allow_dirty: true,
            },
            QueueItemSource::System {
                reason: "git command".to_owned(),
            },
        );
        sync_item.id = sync_id;
        write_queued_item(&store, sync_item, "queued remote sync")?;
    }
    let mut git_item = QueueItem::new(
        QueueItemKind::GitCommand {
            args,
            queue_commit,
            stage_all,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    git_item.id = git_command_id;
    write_queued_item(&store, git_item, "queued git command")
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

fn git_command_needs_remote_sync(args: &[String], queue_commit: bool) -> bool {
    queue_commit || classify_git_command(args) != GitCommandClass::ReadOnly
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
    bytes: Vec<u8>,
    touched_paths: BTreeSet<String>,
}

struct ResolvedQueueUiPreview {
    record: crate::ui_preview_store::UiPreviewRecord,
    images_dir: Utf8PathBuf,
    stale_after_conflict: bool,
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
    // Hash raw diff bytes so distinct non-UTF-8 edits stay distinct.
    let cached_diff = crate::hashing::sha256_hex(&run_git_bytes_at(
        &repo.root,
        ["diff", "--cached", "--binary", "--", path],
    )?);
    let worktree_diff = crate::hashing::sha256_hex(&run_git_bytes_at(
        &repo.root,
        ["diff", "--binary", "--", path],
    )?);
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

    pub fn with_github_api(mut self, api: SharedGitHubApi) -> Self {
        self.github_api = Some(api);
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
        let mut initial_items = Some(self.store.list_items_for_drain()?);
        let mut initial_state = Some(self.store.read_state()?);
        if acquired_lock.recovered_stale {
            self.store.recover_interrupted()?;
            initial_items = Some(self.store.list_items_for_drain()?);
            initial_state = Some(self.store.read_state()?);
        }
        if let Some(items) = initial_items.as_deref() {
            self.store.cleanup_completed_rehearsal_leases_from(items)?;
        }
        let mut report = QueueDrainReport::default();
        loop {
            let state = match initial_state.take() {
                Some(state) => state,
                None => self.store.read_state()?,
            };
            let items = match initial_items.take() {
                Some(items) => items,
                None => self.store.list_items_for_drain()?,
            };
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
            if state.priority_episode.is_some() && priority_episode_needs_close(&items, &state) {
                self.store.reconcile_priority_episode()?;
                continue;
            }
            let selection = queue_selection(&items, &state);
            let mut item = match &selection {
                QueueSelection::Priority { item_id, .. } => {
                    let item = items
                        .iter()
                        .find(|item| item.id == *item_id)
                        .expect("priority selection item exists");
                    item.clone()
                }
                QueueSelection::Ordinary { item_id } => {
                    let item = items
                        .iter()
                        .find(|item| item.id == *item_id)
                        .expect("ordinary selection item exists");
                    item.clone()
                }
                QueueSelection::Retry { item_id } => {
                    // Automatic retries mutate the queue item, so they observe
                    // the same display/start gate as executing a selected item.
                    if !can_start() {
                        return Ok(report);
                    }
                    match self.store.retry_priority_obligation(*item_id) {
                        Ok(Some(_)) | Ok(None) => continue,
                        Err(_) => {
                            self.store.close_priority_episode()?;
                            if let Ok(target) = self.store.read_item(*item_id) {
                                report.blocked = Some(QueueBlockedItem::from_item(&target));
                            }
                            return Ok(report);
                        }
                    }
                }
                QueueSelection::Blocked(blocked) => {
                    report.blocked = Some(blocked.clone());
                    return Ok(report);
                }
                QueueSelection::InvalidPriorityGroup => {
                    bail!("queue priority group is incomplete; refusing to drain");
                }
                QueueSelection::Empty | QueueSelection::Paused => {
                    if matches!(selection, QueueSelection::Empty) {
                        self.store.close_priority_episode_if_idle()?;
                    }
                    return Ok(report);
                }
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
            let was_priority;
            {
                let _claim = self.store.acquire_task_delivery_enqueue_lock()?;
                // Re-read the schedule under the claim lock so an item
                // enqueued concurrently cannot lose to a stale selection.
                let fresh_state = self.store.read_state()?;
                let fresh_items = self.store.list_items_for_drain()?;
                let fresh_selection = queue_selection(&fresh_items, &fresh_state);
                match fresh_selection {
                    QueueSelection::Priority {
                        item_id,
                        bypassed_item_ids,
                    } if item_id == item.id => {
                        let current = fresh_items
                            .iter()
                            .find(|candidate| candidate.id == item.id)
                            .cloned()
                            .unwrap_or(item.clone());
                        // Admission owns the task execution lock before checking Running.
                        // Probe it under the claim lock so neither side can miss the other.
                        if self.store.delivery_execution_busy(&current)? {
                            return Ok(report);
                        }
                        let mut state = fresh_state;
                        record_priority_bypass(
                            &mut state,
                            &fresh_items,
                            item_id,
                            &bypassed_item_ids,
                        );
                        self.store.write_queue_state(&state)?;
                        was_priority = true;
                        item = current;
                        self.mark_running(&mut item)?;
                    }
                    QueueSelection::Ordinary { item_id } if item_id == item.id => {
                        let current = fresh_items
                            .iter()
                            .find(|candidate| candidate.id == item.id)
                            .cloned()
                            .unwrap_or(item.clone());
                        if self.store.delivery_execution_busy(&current)? {
                            return Ok(report);
                        }
                        if fresh_state.priority_episode.is_some() {
                            let mut state = fresh_state;
                            state.priority_episode = None;
                            self.store.write_queue_state(&state)?;
                        }
                        was_priority = false;
                        item = current;
                        self.mark_running(&mut item)?;
                    }
                    _ => continue,
                }
            }
            #[cfg(test)]
            if let Some(hook) = &self.before_execute_item {
                hook(&item);
            }
            let mut item_warnings = Vec::new();
            let execution = crate::git::with_queue_git_context(
                self.execute_item(&mut item, &mut item_warnings),
            )
            .await;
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
            if status == QueueItemStatus::Succeeded {
                report.warnings.extend(item_warnings);
            }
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
            if was_priority {
                self.store
                    .update_priority_episode_after_item(item.id, status)?;
            } else if status.drain_state() == QueueDrainState::Blocked {
                self.store.close_priority_episode_if_retried(item.id)?;
            }
            // Do not stop just because this item became blocked. The next loop
            // selection decides whether runnable priority work may bypass it.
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

    async fn execute_item(
        &self,
        item: &mut QueueItem,
        report_warnings: &mut Vec<String>,
    ) -> Result<()> {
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
                self.execute_task_delivery(item, task_id, &step, destination, report_warnings)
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
                self.execute_remote_push(item, task_id, report_warnings)
                    .await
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

    async fn execute_remote_push(
        &self,
        item: &mut QueueItem,
        task_id: Uuid,
        report_warnings: &mut Vec<String>,
    ) -> Result<()> {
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
        if let PushBranch::Resolved(branch) = &target.branch {
            let branch_name = branch
                .branch_ref
                .strip_prefix("refs/heads/")
                .unwrap_or(&branch.branch_ref);
            report_warnings.extend(self.maybe_close_github_issue_after_push(
                item,
                &repo,
                &store,
                &metadata,
                &branch.remote,
                branch_name,
                &commit.sha,
            ));
        }
        Ok(())
    }

    fn record_issue_close_warning(&self, item: &mut QueueItem, warning: String) -> String {
        let redacted = redact_secrets(&warning);
        item.warnings.push(redacted.clone());
        let _ = self.store.append_log(item.id, redacted.clone());
        let _ = self.store.write_item(item);
        redacted
    }

    fn log_if_github_issue_already_closed(
        &self,
        item: &QueueItem,
        metadata: &TaskMetadata,
        target: &GitHubIssueCloseTarget,
    ) -> bool {
        let Some(closure) = &metadata.github_issue_closure else {
            return false;
        };
        if !closure.repo.matches(&target.repo) || closure.issue_number != target.issue_number {
            return false;
        }
        let _ = self.store.append_log(
            item.id,
            format!(
                "GitHub issue {}#{} was already closed by Forgra",
                target.repo.slug(),
                target.issue_number
            ),
        );
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn maybe_close_github_issue_after_push(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        store: &ArtifactStore,
        metadata: &TaskMetadata,
        remote: &str,
        branch_name: &str,
        commit_sha: &str,
    ) -> Vec<String> {
        let tracker = metadata.tracker_source.as_ref();
        if tracker.is_some_and(|source| !source.is_github_issue()) {
            return Vec::new();
        }
        if tracker.is_none() && metadata.github_source.is_none() {
            return Vec::new();
        }
        let connector_id = tracker
            .map(TrackerItemSource::connector_state_id)
            .unwrap_or_else(|| DEFAULT_GITHUB_CONNECTOR_ID.to_owned());
        let direct_target = metadata
            .github_source
            .as_ref()
            .map(|github| GitHubIssueCloseTarget {
                connector_id: connector_id.clone(),
                repo: github.repo.clone(),
                issue_id: Some(github.issue_id),
                issue_number: github.issue_number,
                issue_url: github.issue_url.clone(),
            });
        if let Some(target) = &direct_target
            && self.log_if_github_issue_already_closed(item, metadata, target)
        {
            return Vec::new();
        }

        let config = match load_connector_config(self.store.base()) {
            Ok(config) => config,
            Err(error) => {
                let subject = direct_target
                    .as_ref()
                    .map(|target| format!("{}#{}", target.repo.slug(), target.issue_number))
                    .unwrap_or_else(|| format!("for task {}", metadata.id));
                let warning = format!(
                    "Skipped closing GitHub issue {subject}: reading connector config failed: {error:#}"
                );
                return vec![self.record_issue_close_warning(item, warning)];
            }
        };
        let target = match direct_target {
            Some(target) => target,
            None => {
                let tracker = tracker.expect("tracker_source present when github_source is absent");
                let Some(resolved) =
                    resolve_legacy_github_issue_close_target(&config, repo, &connector_id, tracker)
                else {
                    let warning = format!(
                        "Skipped closing GitHub issue for task {}: could not resolve GitHub repository or issue number from tracker source '{}'",
                        metadata.id,
                        redact_secrets(&tracker.url)
                    );
                    return vec![self.record_issue_close_warning(item, warning)];
                };
                if self.log_if_github_issue_already_closed(item, metadata, &resolved) {
                    return Vec::new();
                }
                resolved
            }
        };

        let slug = target.repo.slug();
        if github_connector_is_disabled(&config, &target.connector_id) {
            let _ = self.store.append_log(
                item.id,
                format!(
                    "skipped closing GitHub issue {slug}#{} because connector '{}' is disabled",
                    target.issue_number, target.connector_id
                ),
            );
            return Vec::new();
        }
        if let Ok(push_url) = run_git_at(&repo.root, ["remote", "get-url", "--push", "--", remote])
            && let Ok(pushed_repo) = parse_github_remote_url(push_url.trim())
            && !pushed_repo.matches(&target.repo)
        {
            let warning = format!(
                "Skipped closing GitHub issue {slug}#{}: push remote '{remote}' points to {}.",
                target.issue_number,
                pushed_repo.slug()
            );
            return vec![self.record_issue_close_warning(item, warning)];
        }

        let _ = self.set_phase(item, QueuePhase::ClosingIssue);
        let short_sha: String = commit_sha.chars().take(7).collect();
        let api = match self.github_api() {
            Ok(api) => api,
            Err(error) => {
                let warning = format!(
                    "Pushed commit {short_sha}, but failed to close GitHub issue {slug}#{}: {error:#}",
                    target.issue_number
                );
                return vec![self.record_issue_close_warning(item, warning)];
            }
        };
        let closed_issue = match api.close_issue(&target.repo, target.issue_number) {
            Ok(issue) => issue,
            Err(error) => {
                let warning = format!(
                    "Pushed commit {short_sha}, but failed to close GitHub issue {slug}#{}: {error:#}",
                    target.issue_number
                );
                return vec![self.record_issue_close_warning(item, warning)];
            }
        };

        let mut warnings = Vec::new();
        self.record_github_issue_closure(
            item,
            store,
            metadata.id,
            &target,
            &closed_issue,
            commit_sha,
            branch_name,
            &mut warnings,
        );
        self.post_github_issue_close_comment(
            item,
            store,
            api.as_ref(),
            metadata.id,
            &target,
            commit_sha,
            branch_name,
            &mut warnings,
        );
        warnings
    }

    #[allow(clippy::too_many_arguments)]
    fn record_github_issue_closure(
        &self,
        item: &mut QueueItem,
        store: &ArtifactStore,
        task_id: Uuid,
        target: &GitHubIssueCloseTarget,
        closed_issue: &crate::github::GitHubIssue,
        commit_sha: &str,
        branch_name: &str,
        warnings: &mut Vec<String>,
    ) {
        let slug = target.repo.slug();
        let issue_url = if closed_issue.html_url.trim().is_empty() {
            target.issue_url.clone()
        } else {
            closed_issue.html_url.clone()
        };
        let closure = TaskGitHubIssueClosure {
            repo: target.repo.clone(),
            issue_id: target
                .issue_id
                .or_else(|| (closed_issue.id != 0).then_some(closed_issue.id)),
            issue_number: target.issue_number,
            issue_url: issue_url.clone(),
            commit_sha: commit_sha.to_owned(),
            branch: branch_name.to_owned(),
            comment_url: None,
            closed_at: OffsetDateTime::now_utc(),
        };
        if let Err(error) = store.mutate_current_metadata(|current| {
            current.github_issue_closure = Some(closure.clone());
            current.touch();
            Ok(true)
        }) {
            let warning = format!(
                "Closed GitHub issue {slug}#{} but failed to record closure in task metadata: {error:#}",
                target.issue_number
            );
            warnings.push(self.record_issue_close_warning(item, warning));
        }
        let link = CodeHostClosedIssueLink {
            provider: CodeHostProvider::GitHub,
            repo: target.repo.clone(),
            task_id,
            issue_id: closure.issue_id,
            issue_number: target.issue_number,
            issue_url: closure.issue_url.clone(),
            commit_sha: commit_sha.to_owned(),
            branch: branch_name.to_owned(),
            comment_url: None,
            closed_at: closure.closed_at,
        };
        if let Err(error) =
            update_connector_state(self.store.base(), &target.connector_id, |state| {
                state.closed_issue_links.insert(task_id, link);
            })
        {
            let warning = format!(
                "Closed GitHub issue {slug}#{} but failed to record closure in connector state: {error:#}",
                target.issue_number
            );
            warnings.push(self.record_issue_close_warning(item, warning));
        }
        let remote_id_string = target.issue_id.map(|id| id.to_string());
        match remove_backlog_items_for_closed_github_issue(
            self.store.base(),
            &target.connector_id,
            &target.repo,
            remote_id_string.as_deref(),
            target.issue_number,
        ) {
            Ok(0) => {}
            Ok(count) => {
                let _ = self.store.append_log(
                    item.id,
                    format!(
                        "removed {count} pending Backlog item(s) for closed GitHub issue {slug}#{}",
                        target.issue_number
                    ),
                );
            }
            Err(error) => {
                let warning = format!(
                    "Closed GitHub issue {slug}#{} but failed to remove pending Backlog item: {error:#}",
                    target.issue_number
                );
                warnings.push(self.record_issue_close_warning(item, warning));
            }
        }
        let _ = self.store.append_log(
            item.id,
            format!(
                "closed GitHub issue {slug}#{}: {issue_url}",
                target.issue_number
            ),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn post_github_issue_close_comment(
        &self,
        item: &mut QueueItem,
        store: &ArtifactStore,
        api: &dyn crate::github::GitHubApi,
        task_id: Uuid,
        target: &GitHubIssueCloseTarget,
        commit_sha: &str,
        branch_name: &str,
        warnings: &mut Vec<String>,
    ) {
        let slug = target.repo.slug();
        let comment_body = format_direct_push_close_comment(task_id, commit_sha, branch_name);
        match api.create_issue_comment(&target.repo, target.issue_number, &comment_body) {
            Ok(comment) => {
                if let Err(error) = store.mutate_current_metadata(|current| {
                    if let Some(current_closure) = &mut current.github_issue_closure
                        && current_closure.repo.matches(&target.repo)
                        && current_closure.issue_number == target.issue_number
                    {
                        current_closure.comment_url = Some(comment.html_url.clone());
                        current.touch();
                        return Ok(true);
                    }
                    Ok(false)
                }) {
                    let warning = format!(
                        "Closed GitHub issue {slug}#{} but failed to record closing comment in task metadata: {error:#}",
                        target.issue_number
                    );
                    warnings.push(self.record_issue_close_warning(item, warning));
                }
                if let Err(error) =
                    update_connector_state(self.store.base(), &target.connector_id, |state| {
                        if let Some(existing) = state.closed_issue_links.get_mut(&task_id) {
                            existing.comment_url = Some(comment.html_url.clone());
                        }
                    })
                {
                    let warning = format!(
                        "Closed GitHub issue {slug}#{} but failed to record closing comment in connector state: {error:#}",
                        target.issue_number
                    );
                    warnings.push(self.record_issue_close_warning(item, warning));
                }
                let _ = self.store.append_log(
                    item.id,
                    format!(
                        "commented on GitHub issue {slug}#{}: {}",
                        target.issue_number, comment.html_url
                    ),
                );
            }
            Err(error) => {
                let warning = format!(
                    "Closed GitHub issue {slug}#{}, but posting closing comment failed: {error:#}",
                    target.issue_number
                );
                warnings.push(self.record_issue_close_warning(item, warning));
            }
        }
    }

    async fn execute_task_delivery(
        &self,
        item: &mut QueueItem,
        task_id: Uuid,
        _step: &str,
        destination: QueueTaskDeliveryDestination,
        report_warnings: &mut Vec<String>,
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
        self.drive_task_delivery_rehearsal(item, &mut context, destination, report_warnings)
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
        report_warnings: &mut Vec<String>,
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
            match self
                .finish_task_delivery(item, context, &destination, &rehearsal, report_warnings)
                .await?
            {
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

    async fn finish_task_delivery(
        &self,
        item: &mut QueueItem,
        context: &mut TaskDeliveryRehearsalContext,
        destination: &QueueTaskDeliveryDestination,
        rehearsal: &TaskDeliveryRehearsal,
        report_warnings: &mut Vec<String>,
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
                    report_warnings,
                )
                .await?;
                Ok(TaskDeliveryFinishOutcome::Completed)
            }
        }
    }

    fn record_task_delivery_driver_failure(
        &self,
        item: &mut QueueItem,
        error: &anyhow::Error,
    ) -> Result<()> {
        if item.status == QueueItemStatus::WaitingForUser {
            return Ok(());
        }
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

    fn record_pr_ui_preview_warning(
        &self,
        item: &mut QueueItem,
        report_warnings: &mut Vec<String>,
        warning: String,
    ) {
        let redacted = crate::log_redaction::redact_transcript_text(&warning);
        item.warnings.push(redacted.clone());
        let _ = self.store.append_log(item.id, redacted.clone());
        let _ = self.store.write_item(item);
        report_warnings.push(redacted);
    }

    /// Resolve the UI preview for a rehearsed PR: reuse the task-owned
    /// `git`-step snapshot (falling back to `.forgra/ui-previews/<id>/`)
    /// when its diff digest matches the rehearsed patch, otherwise
    /// run/refresh the preview in the queue (on-demand for non-PR tasks,
    /// or after conflict edits changed the patch). Failures are
    /// non-blocking warnings on the queue item and drain report.
    async fn resolve_queue_pr_ui_preview(
        &self,
        item: &mut QueueItem,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        repo: &GitRepo,
        rehearsal: &TaskDeliveryRehearsal,
        report_warnings: &mut Vec<String>,
    ) -> Option<ResolvedQueueUiPreview> {
        let patch_bytes = match std::fs::read(&rehearsal.rehearsed_patch_path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.record_pr_ui_preview_warning(
                    item,
                    report_warnings,
                    format!("UI preview skipped: reading rehearsed patch failed: {error:#}"),
                );
                return None;
            }
        };
        if patch_bytes.is_empty() {
            return None;
        }
        let diff_digest = crate::ui_preview_store::diff_digest_for_patch(
            Some(&rehearsal.base_head),
            &patch_bytes,
        );
        // Inspect the latest `git` execution's preview first so a newer `git`
        // attempt never silently reuses an older rework's preview.
        let saved_ref = metadata
            .step_executions
            .iter()
            .rev()
            .find(|execution| execution.step_id == "git")
            .and_then(|execution| execution.ui_preview.clone())
            .or_else(|| {
                metadata
                    .step_executions
                    .iter()
                    .rev()
                    .find_map(|execution| execution.ui_preview.clone())
            });
        let base = self.store.base().to_path_buf();
        let load_saved = |saved: &crate::artifacts::TaskUiPreviewRef| -> Option<(
            crate::ui_preview_store::UiPreviewRecord,
            Utf8PathBuf,
        )> {
            if saved.warning.is_some() {
                return None;
            }
            let dest = store.root().join(&saved.snapshot_dir);
            if let Ok(loaded) = crate::ui_preview_store::load_task_ui_preview_snapshot(&dest) {
                return Some(loaded);
            }
            // Fall back to `.forgra/ui-previews/<preview_id>/` when the
            // task-owned snapshot is missing but the cache still holds it.
            let record = crate::ui_preview_store::load_preview(&base, saved.preview_id).ok()?;
            let images_dir = crate::ui_preview_store::preview_images_dir(&base, saved.preview_id);
            crate::ui_preview_store::preview_images_present(&images_dir, &record)
                .then_some((record, images_dir))
        };
        if let Some(saved) = &saved_ref
            && saved.diff_digest == diff_digest
            && let Some((record, images_dir)) = load_saved(saved)
        {
            return Some(ResolvedQueueUiPreview {
                record,
                images_dir,
                stale_after_conflict: false,
            });
        }
        // Missing or stale preview: run/refresh against the rehearsed patch.
        let _ = self.set_phase(item, QueuePhase::PreviewingUi);
        let preview_id = Uuid::new_v4();
        let mut keep_ids: std::collections::BTreeSet<Uuid> = metadata
            .step_executions
            .iter()
            .filter_map(|execution| execution.ui_preview.as_ref().map(|r| r.preview_id))
            .collect();
        keep_ids.insert(preview_id);
        let git_execution = metadata
            .step_executions
            .iter()
            .rev()
            .find(|execution| execution.step_id == "git")
            .or_else(|| metadata.step_executions.last());
        let config = crate::ui_preview_runner::UiPreviewRunConfig {
            base: base.clone(),
            config_base: None,
            preview_id,
            source: crate::ui_preview_store::UiPreviewSourceSpec::TaskStep {
                task_id: metadata.id,
                step_id: "git".to_owned(),
                execution_sequence: git_execution.map(|execution| execution.sequence),
                title_hint: "git".to_owned(),
            },
            patch_input: Some(crate::ui_preview_store::TaskPatchPreviewInput {
                repo_root: repo.root.clone(),
                base_rev: Some(rehearsal.base_head.clone()),
                patch: patch_bytes,
                target_label: "git".to_owned(),
            }),
            timeout: std::time::Duration::from_secs(
                crate::ui_preview_runner::PR_UI_PREVIEW_TIMEOUT_SECS,
            ),
            keep_ids,
            token: CancellationToken::new(),
            force_rerun: false,
            progress_callback: None,
        };
        let fallback_previous = |item: &mut QueueItem,
                                 report_warnings: &mut Vec<String>,
                                 reason: &str|
         -> Option<ResolvedQueueUiPreview> {
            let fallback = saved_ref.as_ref().and_then(load_saved);
            let warning = if fallback.is_some() {
                format!(
                    "{reason}; falling back to the earlier git-step UI preview captured before conflict resolution"
                )
            } else {
                format!("{reason}; continuing without UI preview")
            };
            self.record_pr_ui_preview_warning(item, report_warnings, warning);
            fallback.map(|(record, images_dir)| ResolvedQueueUiPreview {
                record,
                images_dir,
                stale_after_conflict: true,
            })
        };
        match crate::ui_preview_runner::run_ui_preview_headless(self.adapters.clone(), config).await
        {
            crate::ui_preview_runner::UiPreviewExecutionResult::Completed {
                record,
                cache_hit,
                ..
            } => {
                let images_src = crate::ui_preview_store::preview_images_dir(&base, record.id);
                // Persist a task-owned snapshot when a git execution
                // exists to host it (normal case), updating its ref.
                let host_execution_dir = metadata
                    .step_executions
                    .iter()
                    .rev()
                    .find(|execution| execution.step_id == "git")
                    .or_else(|| metadata.step_executions.last())
                    .map(|execution| execution.execution_dir.clone());
                if let Some(host_dir) = host_execution_dir {
                    let snapshot_dir = format!("{host_dir}/ui-preview");
                    let dest = store.root().join(&snapshot_dir);
                    let saved_snapshot = crate::ui_preview_store::save_task_ui_preview_snapshot(
                        &dest,
                        &record,
                        &images_src,
                    )
                    .is_ok();
                    if let Some(execution) = metadata
                        .step_executions
                        .iter_mut()
                        .rev()
                        .find(|execution| execution.execution_dir == host_dir)
                    {
                        execution.ui_preview = Some(crate::artifacts::TaskUiPreviewRef {
                            preview_id: record.id,
                            snapshot_dir: snapshot_dir.clone(),
                            diff_digest: diff_digest.clone(),
                            change_count: record.changes.len(),
                            summary: record.summary.clone(),
                            cache_hit,
                            warning: None,
                        });
                    }
                    let _ = store.write_runtime_metadata_preserving_user_fields(metadata);
                    if saved_snapshot
                        && let Ok((loaded_record, loaded_images)) =
                            crate::ui_preview_store::load_task_ui_preview_snapshot(&dest)
                    {
                        return Some(ResolvedQueueUiPreview {
                            record: loaded_record,
                            images_dir: loaded_images,
                            stale_after_conflict: false,
                        });
                    }
                }
                Some(ResolvedQueueUiPreview {
                    record: *record,
                    images_dir: images_src,
                    stale_after_conflict: false,
                })
            }
            crate::ui_preview_runner::UiPreviewExecutionResult::Failed { message, .. } => {
                let reason = format!("UI preview refresh failed: {message}");
                fallback_previous(item, report_warnings, &reason)
            }
            crate::ui_preview_runner::UiPreviewExecutionResult::TimedOut => {
                fallback_previous(item, report_warnings, "UI preview refresh timed out")
            }
            crate::ui_preview_runner::UiPreviewExecutionResult::Cancelled => {
                self.record_pr_ui_preview_warning(
                    item,
                    report_warnings,
                    "UI preview refresh cancelled; continuing without it".to_owned(),
                );
                None
            }
        }
    }

    async fn publish_rehearsal_as_pull_request(
        &self,
        item: &mut QueueItem,
        repo: &GitRepo,
        ctx: TaskPullRequestPublishContext<'_>,
        report_warnings: &mut Vec<String>,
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
        let tracker_source = metadata.tracker_source();
        let closing_issue = github_closing_issue_for_pr(
            tracker_source.as_ref(),
            metadata.github_source.as_ref(),
            &github_repo,
        );
        let branch = requested_branch
            .map(|branch| branch.trim().to_owned())
            .filter(|branch| !branch.is_empty())
            .unwrap_or_else(|| generated_task_branch(metadata, &rehearsal.commit_message.subject));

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

        let mut body = tracker_pr_body_with_github_closing_issue(
            metadata.id,
            rehearsal.commit_message.body.as_deref(),
            tracker_source.as_ref(),
            closing_issue.as_deref(),
        );
        let pr_ui_preview_enabled = metadata
            .runtime_options
            .as_ref()
            .is_none_or(|options| options.pr_ui_preview);
        if pr_ui_preview_enabled
            && let Some(resolved) = self
                .resolve_queue_pr_ui_preview(
                    item,
                    store,
                    metadata,
                    repo,
                    rehearsal,
                    report_warnings,
                )
                .await
            && !resolved.record.changes.is_empty()
        {
            self.set_phase(item, QueuePhase::UploadingUiPreview)?;
            match crate::pr_ui_preview::publish_ui_preview_assets(
                &repo.root,
                &github_repo,
                metadata.id,
                &resolved.record,
                &resolved.images_dir,
            ) {
                Ok(urls) => {
                    body = crate::pr_ui_preview::format_pr_body_with_ui_preview(
                        metadata.id,
                        rehearsal.commit_message.body.as_deref(),
                        tracker_source.as_ref(),
                        closing_issue.as_deref(),
                        &resolved.record,
                        &github_repo,
                        &branch_commit,
                        Some(&urls),
                        resolved.stale_after_conflict,
                    );
                }
                Err(error) => {
                    self.record_pr_ui_preview_warning(
                        item,
                        report_warnings,
                        format!("UI preview images could not be uploaded: {error:#}"),
                    );
                    body = crate::pr_ui_preview::format_pr_body_with_ui_preview(
                        metadata.id,
                        rehearsal.commit_message.body.as_deref(),
                        tracker_source.as_ref(),
                        closing_issue.as_deref(),
                        &resolved.record,
                        &github_repo,
                        &branch_commit,
                        None,
                        resolved.stale_after_conflict,
                    );
                }
            }
        }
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
                item, &repo, &staged, &source, None, &repo.root, &repo.root, false,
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
        let patch = match fs::read(&patch_path) {
            Ok(patch) => patch,
            Err(error) => {
                let message = format!("preserved rehearsed patch could not be read: {patch_path}");
                self.block_started_task_delivery_recovery(item, &message)?;
                return Err(error).with_context(|| message);
            }
        };
        if is_blank_patch(&patch) {
            let message = format!("preserved rehearsed patch is blank: {patch_path}");
            self.block_started_task_delivery_recovery(item, &message)?;
            bail!("{message}");
        }
        let touched_paths = GitRepo::patch_touched_paths_from_bytes(&patch);
        if touched_paths.is_empty() {
            let message = format!(
                "preserved rehearsed patch is corrupt or truncated: no touched paths were found in {patch_path}"
            );
            self.block_started_task_delivery_recovery(item, &message)?;
            bail!("{message}");
        }
        Ok(StartedReplayPatch {
            path: patch_path,
            bytes: patch,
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
                &replay.bytes,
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
        if !patch_bytes_match(&replay.bytes, &actual_patch) {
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
        expected_patch: &[u8],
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

        let actual_patch = match run_git_bytes_at(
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
        if !patch_bytes_match(expected_patch, &actual_patch) {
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
        let validation = validate_task_delivery_metadata(patch, metadata).and_then(|()| {
            if metadata.plan_group().is_some() {
                let store = ArtifactStore::find_from(&self.store.base, metadata.id)?;
                crate::task_runner::plan_subtasks::check_delivery(&store, metadata)?;
            }
            Ok(())
        });
        if let Err(error) = validation {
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
        if item.task_delivery_rehearsal.is_none() {
            item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
                target_head_ref: run_git_at(
                    &repo.root,
                    ["rev-parse", "--symbolic-full-name", "HEAD"],
                )
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
                base_head: Some(base_head.to_owned()),
                attempt_count,
                pooled_worktree_path: Some(rehearsal_worktree.clone()),
                rehearsed_patch_path: None,
                failure_reason: None,
                target_replay_started: false,
            });
            self.store.write_item(item)?;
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
            let task_patch = fs::read(patch_path).ok();
            let context = QueueConflictResolutionContext {
                title: "Resolve the git apply conflicts for this Forgra task.".to_owned(),
                scope: "Only edit and stage paths touched by the queued task patch.".to_owned(),
                source: redact_secrets(source),
                task_context: Some(task_conflict_context(
                    store,
                    metadata,
                    metadata.runtime_graph().as_ref(),
                    touched_paths,
                    task_patch.as_deref(),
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
        let persisted_message = item
            .generated_commit_message
            .clone()
            .and_then(|message| normalize_commit_message(message).ok());
        let commit_message = if let Some(message) = persisted_message {
            self.store
                .append_log(item.id, "reusing persisted queue commit message")?;
            message
        } else {
            let preferred_message = workflow_final_commit_message(store, metadata)?;
            self.prepare_commit_message(
                item,
                &rehearsal_repo,
                &files,
                source,
                preferred_message,
                &repo.root,
                &rehearsal_process_cwd,
                true,
            )
            .await?
        };

        let rehearsed_patch = GitRepo::diff_binary(&rehearsal_worktree)?;
        if is_blank_patch(&rehearsed_patch) {
            item.status = QueueItemStatus::Failed;
            item.error = Some("rehearsed patch produced no diff".to_owned());
            bail!("rehearsed patch produced no diff");
        }
        let rehearsed_patch_path = self.store.rehearsed_patch_path(item.id, attempt_count);
        write_atomic_bytes(&rehearsed_patch_path, &rehearsed_patch)
            .with_context(|| format!("writing rehearsed queue patch {rehearsed_patch_path}"))?;
        if let Some(rehearsal) = item.task_delivery_rehearsal.as_mut() {
            rehearsal.rehearsed_patch_path = Some(rehearsed_patch_path.clone());
        }
        if let Some(conflict_resolution) = item.conflict_resolution.as_mut() {
            let resolved_patch_path = self.store.resolved_patch_path(item.id, attempt_count);
            write_atomic_bytes(&resolved_patch_path, &rehearsed_patch)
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
            conflict_resolution.muse_request = None;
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
        let config = crate::runtime_config::load_repo_launch_config(&repo.root, self.store.base())?;
        let (model_catalog, _model_catalog_warning) = load_tui_model_catalog(&repo.root);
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
        let muse = (profile.harness.real_kind() == crate::workflows::types::HarnessKind::Muse)
            .then(|| crate::muse::Recovery {
                path: self.store.logs_dir().join(format!("{}-muse.json", item.id)),
                fresh: false,
            });
        let (acp_recovery, clarification) = if let Some(token) = item
            .conflict_resolution
            .as_ref()
            .and_then(|c| c.muse_request.as_deref())
        {
            let owner = muse.as_ref().context("Muse conflict handler changed")?;
            crate::muse::Recovery::validate_queue(&owner.path, token)?;
            (None, None)
        } else if profile.harness.is_acp() {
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
        let codex_process_owner =
            if profile.harness.real_kind() == crate::workflows::types::HarnessKind::Codex {
                Some(
                    CodexProcessPool::global()
                        .acquire_owner_with_environment(process_cwd, project_environment.clone())?,
                )
            } else {
                None
            };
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
                HarnessExecutionControl::default()
                    .with_question_auto_answer(config.questions.auto_answer),
                acp_logs,
                HarnessExecutionWorkspace::new(
                    codex_process_owner,
                    Some(cwd.to_path_buf()),
                    project_environment,
                )
                .with_catalog_root(&repo.root)
                .with_muse(muse)
                .with_acp_recovery(acp_recovery)
                .with_prompt_snapshot(item.prompt_snapshot.clone()),
            ),
        };
        if let Some(metadata) = item.conflict_resolution.as_mut()
            && metadata.muse_request.take().is_some()
        {
            // Muse may consume or replace the validated request during execution.
            metadata.question_answer = None;
            self.store.persist_item(item)?;
        }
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
                    let first = &q.question.first;
                    if first.kind.is_muse() {
                        let token = crate::acp::question_request_token(&first.question)
                            .context("Missing Muse request token")?;
                        crate::muse::Recovery::validate_queue(
                            &self.store.logs_dir().join(format!("{}-muse.json", item.id)),
                            token,
                        )?;
                        item.conflict_resolution
                            .as_mut()
                            .context("Missing conflict state")?
                            .muse_request = Some(token.to_owned());
                    }
                    self.wait_for_conflict_answer(
                        item,
                        conflict_question_text(first),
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
                &repo.root,
                &repo.root,
                false,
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
        config_root: &Utf8Path,
        process_cwd: &Utf8Path,
        isolated_worktree: bool,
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
                        config_root,
                        process_cwd,
                        isolated_worktree,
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
                    config_root,
                    process_cwd,
                    isolated_worktree,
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
        config_root: &Utf8Path,
        process_cwd: &Utf8Path,
        isolated_worktree: bool,
    ) -> Result<QueueCommitMessage> {
        let config =
            crate::runtime_config::load_repo_launch_config(config_root, self.store.base())?;
        self.set_phase(item, QueuePhase::GeneratingCommitMessage)?;
        let (model_catalog, _model_catalog_warning) = load_tui_model_catalog(config_root);
        let profile = self.profile_for_role_or_default(&config, &model_catalog, HarnessRole::Git);
        let project_environment =
            self.project_environment_for_config(process_cwd, &config, item.id)?;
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
        let codex_process_owner =
            if profile.harness.real_kind() == crate::workflows::types::HarnessKind::Codex {
                Some(
                    CodexProcessPool::global()
                        .acquire_owner_with_environment(process_cwd, project_environment.clone())?,
                )
            } else {
                None
            };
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
                HarnessExecutionWorkspace::new(codex_process_owner, None, project_environment)
                    .with_catalog_root(config_root)
                    .with_prompt_snapshot(item.prompt_snapshot.clone()),
            ),
        };
        let guard = if isolated_worktree {
            Some(crate::task_runner::ReadOnlyWorktreeGuard::capture(
                process_cwd,
            )?)
        } else {
            None
        };
        let observer = if isolated_worktree {
            None
        } else {
            Some(crate::task_runner::CheckoutChangeObserver::capture(
                process_cwd,
            )?)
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
        if let Some(guard) = &guard
            && let Some(warning) =
                guard.detect_warning("Queue commit message", "queue_commit_message", 1)?
        {
            guard.restore_baseline()?;
            self.store
                .append_log(item.id, format!("warning: {}", warning.summary))?;
        }
        if let Some(observer) = &observer
            && let Some(warning) = observer.detect_warning("Queue commit message")?
        {
            self.store
                .append_log(item.id, format!("warning: {warning}"))?;
        }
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
            .map(|profile| {
                crate::harness_config::effective_profile_from_base_with_preset(
                    catalog,
                    Some(role),
                    profile,
                    config.model_preset,
                )
            })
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

enum QueueDrainDecision {
    Runnable,
    Blocked(QueueBlockedItem),
    Empty,
}

fn queue_drain_decision(items: &[QueueItem]) -> QueueDrainDecision {
    for item in items {
        match item.status.drain_state() {
            QueueDrainState::Completed => continue,
            QueueDrainState::Runnable => return QueueDrainDecision::Runnable,
            QueueDrainState::Blocked => {
                return QueueDrainDecision::Blocked(QueueBlockedItem::from_item(item));
            }
        }
    }
    QueueDrainDecision::Empty
}

pub fn has_runnable_pending_item(items: &[QueueItem]) -> bool {
    matches!(queue_drain_decision(items), QueueDrainDecision::Runnable)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueSelection {
    Priority {
        item_id: Uuid,
        bypassed_item_ids: Vec<Uuid>,
    },
    Retry {
        item_id: Uuid,
    },
    Ordinary {
        item_id: Uuid,
    },
    Blocked(QueueBlockedItem),
    InvalidPriorityGroup,
    Empty,
    Paused,
}

fn validate_priority_groups(
    items: &[QueueItem],
    groups: &[QueuePriorityGroup],
    episode: Option<&QueuePriorityEpisode>,
) -> Result<(), String> {
    let mut group_ids = BTreeSet::new();
    let mut sequences = BTreeSet::new();
    let mut member_ids = BTreeSet::new();
    for group in groups {
        if !group_ids.insert(group.id) {
            return Err(format!("duplicate priority group {}", group.id));
        }
        if !sequences.insert(group.sequence) {
            return Err(format!(
                "duplicate priority group sequence {}",
                group.sequence
            ));
        }
        let git = items
            .iter()
            .find(|item| item.id == group.git_command_id)
            .ok_or_else(|| {
                format!(
                    "priority group {} is missing git command {}",
                    group.id, group.git_command_id
                )
            })?;
        let QueueItemKind::GitCommand {
            args, queue_commit, ..
        } = &git.kind
        else {
            return Err(format!(
                "priority group {} git command {} has the wrong kind",
                group.id, group.git_command_id
            ));
        };
        if !member_ids.insert(git.id) {
            return Err(format!(
                "queue item {} belongs to multiple priority groups",
                git.id
            ));
        }
        if git_command_needs_remote_sync(args, *queue_commit) && group.remote_sync_id.is_none() {
            return Err(format!(
                "priority group {} is missing its remote sync prerequisite",
                group.id
            ));
        }
        if let Some(sync_id) = group.remote_sync_id {
            if sync_id == git.id {
                return Err(format!(
                    "priority group {} prerequisite cites its own git command",
                    group.id
                ));
            }
            let sync = items
                .iter()
                .find(|item| item.id == sync_id)
                .ok_or_else(|| {
                    format!(
                        "priority group {} is missing remote sync prerequisite {}",
                        group.id, sync_id
                    )
                })?;
            if !matches!(sync.kind, QueueItemKind::RemoteSync { .. }) {
                return Err(format!(
                    "priority group {} prerequisite {} has the wrong kind",
                    group.id, sync_id
                ));
            }
            if !member_ids.insert(sync.id) {
                return Err(format!(
                    "queue item {} belongs to multiple priority groups",
                    sync.id
                ));
            }
        }
    }
    if let Some(episode) = episode {
        let mut episode_groups = BTreeSet::new();
        for group_id in &episode.group_ids {
            if !episode_groups.insert(*group_id) {
                return Err(format!(
                    "priority episode {} repeats group {}",
                    episode.id, group_id
                ));
            }
            let group = groups
                .iter()
                .find(|group| group.id == *group_id)
                .ok_or_else(|| {
                    format!(
                        "priority episode {} references missing group {}",
                        episode.id, group_id
                    )
                })?;
            if group.episode_id != episode.id {
                return Err(format!(
                    "priority group {} does not belong to active episode {}",
                    group.id, episode.id
                ));
            }
        }
    }
    Ok(())
}

fn priority_group_member_ids(group: &QueuePriorityGroup) -> Vec<Uuid> {
    let mut ids = Vec::with_capacity(2);
    if let Some(sync_id) = group.remote_sync_id {
        ids.push(sync_id);
    }
    ids.push(group.git_command_id);
    ids
}

fn item_is_priority_member(groups: &[QueuePriorityGroup], item_id: Uuid) -> bool {
    priority_member_group(groups, item_id).is_some()
}

fn priority_episode_suspended(items: &[QueueItem], groups: &[QueuePriorityGroup]) -> bool {
    items.iter().any(|item| {
        item.status == QueueItemStatus::ConfirmationRequired
            && item_is_priority_member(groups, item.id)
    })
}

fn priority_episode_needs_close(items: &[QueueItem], state: &QueueState) -> bool {
    let Some(episode) = state.priority_episode.as_ref() else {
        return false;
    };
    active_priority_groups(items, &state.priority_groups)
        .into_iter()
        .flat_map(priority_group_member_ids)
        .any(|item_id| {
            let Some(item) = items.iter().find(|item| item.id == item_id) else {
                return false;
            };
            match item.status {
                QueueItemStatus::Blocked => !episode.bypassed_item_ids.contains(&item_id),
                QueueItemStatus::Failed
                | QueueItemStatus::Conflict
                | QueueItemStatus::WaitingForUser
                | QueueItemStatus::Interrupted
                | QueueItemStatus::Cancelled => true,
                _ => false,
            }
        })
}

fn ensure_priority_episode(state: &mut QueueState) -> &mut QueuePriorityEpisode {
    if state.priority_episode.is_none() {
        state.priority_episode = Some(QueuePriorityEpisode {
            id: Uuid::new_v4(),
            group_ids: Vec::new(),
            bypassed_item_ids: Vec::new(),
            retried_item_ids: Vec::new(),
            suspended_for_confirmation: false,
        });
    }
    state
        .priority_episode
        .as_mut()
        .expect("priority episode ensured")
}

fn associate_priority_group_with_active_episode(state: &mut QueueState, group_id: Uuid) -> Uuid {
    let episode_id = {
        let episode = ensure_priority_episode(state);
        if !episode.group_ids.contains(&group_id) {
            episode.group_ids.push(group_id);
        }
        episode.id
    };
    if let Some(group) = state
        .priority_groups
        .iter_mut()
        .find(|group| group.id == group_id)
    {
        group.episode_id = episode_id;
    }
    episode_id
}

fn record_priority_bypass(
    state: &mut QueueState,
    items: &[QueueItem],
    selected_item_id: Uuid,
    bypassed_item_ids: &[Uuid],
) {
    let selected_group_id =
        priority_member_group(&state.priority_groups, selected_item_id).map(|group| group.id);
    match selected_group_id {
        Some(group_id) => {
            associate_priority_group_with_active_episode(state, group_id);
        }
        None => {
            ensure_priority_episode(state);
        }
    }
    let episode = state
        .priority_episode
        .as_mut()
        .expect("priority episode ensured");
    for item_id in bypassed_item_ids {
        if !episode.bypassed_item_ids.contains(item_id)
            && !episode.retried_item_ids.contains(item_id)
        {
            episode.bypassed_item_ids.push(*item_id);
        }
    }
    // Keep durable retry obligations in effective queue order: active priority
    // groups first, then the ordinary queue order.
    episode.bypassed_item_ids.sort_by_key(|item_id| {
        items
            .iter()
            .position(|item| item.id == *item_id)
            .unwrap_or(usize::MAX)
    });
}

fn queue_selection(items: &[QueueItem], state: &QueueState) -> QueueSelection {
    if validate_priority_groups(
        items,
        &state.priority_groups,
        state.priority_episode.as_ref(),
    )
    .is_err()
    {
        return QueueSelection::InvalidPriorityGroup;
    }
    let active = active_priority_groups(items, &state.priority_groups);
    let active_member_ids: BTreeSet<Uuid> = active
        .iter()
        .flat_map(|group| priority_group_member_ids(group))
        .collect();
    let find_item = |id: Uuid| items.iter().find(|item| item.id == id);

    let mut lane_bypassed: Vec<Uuid> = Vec::new();
    let mut candidate: Option<Uuid> = None;
    let mut stopped_by: Option<Uuid> = None;
    'lane: for group in &active {
        for member_id in priority_group_member_ids(group) {
            let Some(item) = find_item(member_id) else {
                continue;
            };
            match item.status {
                QueueItemStatus::Succeeded | QueueItemStatus::Reworked => continue,
                QueueItemStatus::Cancelled => {
                    if priority_group_stage(group, member_id) == Some(0) {
                        // Never cross a cancelled prerequisite to run its dependent command.
                        stopped_by = Some(item.id);
                        break 'lane;
                    }
                    continue;
                }
                QueueItemStatus::Pending => {
                    candidate = Some(item.id);
                    break 'lane;
                }
                QueueItemStatus::Blocked => {
                    lane_bypassed.push(item.id);
                    break;
                }
                _ => {
                    stopped_by = Some(item.id);
                    break 'lane;
                }
            }
        }
    }

    let ordinary_head = items.iter().find(|item| {
        !active_member_ids.contains(&item.id)
            && item.status.drain_state() != QueueDrainState::Completed
    });

    if let Some(candidate_id) = candidate {
        return match ordinary_head {
            Some(head) if head.status == QueueItemStatus::Blocked => {
                let mut bypassed = lane_bypassed;
                bypassed.push(head.id);
                QueueSelection::Priority {
                    item_id: candidate_id,
                    bypassed_item_ids: bypassed,
                }
            }
            Some(head)
                if head.status != QueueItemStatus::Pending
                    && head.status != QueueItemStatus::Running =>
            {
                if state.paused {
                    QueueSelection::Paused
                } else {
                    QueueSelection::Blocked(QueueBlockedItem::from_item(head))
                }
            }
            _ => QueueSelection::Priority {
                item_id: candidate_id,
                bypassed_item_ids: lane_bypassed,
            },
        };
    }

    if let Some(stopped_id) = stopped_by {
        let report_id = lane_bypassed.first().copied().unwrap_or(stopped_id);
        let report_item = find_item(report_id)
            .or_else(|| find_item(stopped_id))
            .expect("stopped priority item exists");
        return QueueSelection::Blocked(QueueBlockedItem::from_item(report_item));
    }
    if state.paused {
        return QueueSelection::Paused;
    }
    if let Some(episode) = &state.priority_episode
        && !priority_episode_needs_close(items, state)
    {
        let suspended = episode.suspended_for_confirmation
            || priority_episode_suspended(items, &state.priority_groups);
        if !suspended {
            let retry_item = episode
                .bypassed_item_ids
                .iter()
                .enumerate()
                .filter(|(_, item_id)| !episode.retried_item_ids.contains(item_id))
                .filter(|(_, item_id)| {
                    find_item(**item_id).is_some_and(|item| item.status == QueueItemStatus::Blocked)
                })
                .min_by_key(|(stored_index, item_id)| {
                    (
                        items
                            .iter()
                            .position(|item| item.id == **item_id)
                            .unwrap_or(usize::MAX),
                        *stored_index,
                    )
                })
                .map(|(_, item_id)| *item_id);
            if let Some(item_id) = retry_item {
                return QueueSelection::Retry { item_id };
            }
        }
    }
    if let Some(first_bypassed) = lane_bypassed.first()
        && let Some(item) = find_item(*first_bypassed)
    {
        return QueueSelection::Blocked(QueueBlockedItem::from_item(item));
    }
    for item in items
        .iter()
        .filter(|item| !active_member_ids.contains(&item.id))
    {
        match item.status.drain_state() {
            QueueDrainState::Completed => continue,
            QueueDrainState::Runnable => {
                return QueueSelection::Ordinary { item_id: item.id };
            }
            QueueDrainState::Blocked => {
                return QueueSelection::Blocked(QueueBlockedItem::from_item(item));
            }
        }
    }
    QueueSelection::Empty
}

pub fn queue_work_eligible(items: &[QueueItem], state: &QueueState) -> bool {
    matches!(
        queue_selection(items, state),
        QueueSelection::Priority { .. }
            | QueueSelection::Retry { .. }
            | QueueSelection::Ordinary { .. }
    )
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

fn patch_bytes_match(expected: &[u8], actual: &[u8]) -> bool {
    fn trim(bytes: &[u8]) -> &[u8] {
        let mut end = bytes.len();
        while end > 0 && matches!(bytes[end - 1], b'\r' | b'\n') {
            end -= 1;
        }
        &bytes[..end]
    }
    trim(expected) == trim(actual)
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

pub(crate) fn generated_task_branch(metadata: &TaskMetadata, commit_subject: &str) -> String {
    tracker_branch_name_for_task(
        metadata.id,
        metadata.tracker_source().as_ref(),
        commit_subject,
    )
}

fn resolve_legacy_github_issue_close_target(
    config: &ConnectorConfig,
    repo: &GitRepo,
    connector_id: &str,
    tracker: &TrackerItemSource,
) -> Option<GitHubIssueCloseTarget> {
    let parsed_url = parse_github_issue_url(&tracker.url);
    let issue_number = tracker
        .remote_key
        .trim()
        .trim_start_matches('#')
        .parse::<u64>()
        .ok()
        .filter(|number| *number > 0)
        .or_else(|| parsed_url.as_ref().map(|(_, number)| *number))?;
    let issue_id = tracker
        .remote_id
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0);
    let config_repo = config
        .trackers
        .get(connector_id)
        .filter(|tracker_config| tracker_config.provider == TrackerProvider::GitHub)
        .and_then(|tracker_config| tracker_config.repo.clone());
    let resolved_repo = config_repo
        .or_else(|| parsed_url.map(|(parsed_repo, _)| parsed_repo))
        .or_else(|| infer_repo_from_origin(&repo.root).ok())?;
    Some(GitHubIssueCloseTarget {
        connector_id: connector_id.to_owned(),
        repo: resolved_repo,
        issue_id,
        issue_number,
        issue_url: tracker.url.clone(),
    })
}

fn github_connector_is_disabled(config: &ConnectorConfig, connector_id: &str) -> bool {
    if let Some(tracker_config) = config
        .trackers
        .get(connector_id)
        .filter(|tracker_config| tracker_config.provider == TrackerProvider::GitHub)
    {
        return !tracker_config.enabled;
    }
    let mut has_github_tracker = false;
    for tracker_config in config.trackers.values() {
        if tracker_config.provider == TrackerProvider::GitHub {
            has_github_tracker = true;
            if tracker_config.enabled {
                return false;
            }
        }
    }
    has_github_tracker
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

pub(crate) fn valid_workflow_commit_subject(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
) -> Option<String> {
    let message = workflow_final_commit_message(store, metadata).ok()??;
    let message = normalize_commit_message(message).ok()?;
    Some(message.subject)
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
mod tests;
