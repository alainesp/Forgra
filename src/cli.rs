use std::fmt::Write as _;
use std::future::Future;
use std::io::{self, IsTerminal, Write};
use std::process;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use clap::{Args, CommandFactory, Parser, Subcommand};
use serde::Serialize;
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, TaskMetadata, TaskStatus, current_utf8_dir, read_json, task_metadata_path,
};
use crate::automation::{
    AutomationLockState, AutomationLockStatus, AutomationRunReport, AutomationStatusReport,
    automation_status, reset_automation_state, run_automation, unlock_automation_lock,
};
use crate::doctor::{DoctorOptions, format_report, run_doctor_with_options};
use crate::git::{
    GitRepo, PooledWorktreeSlotInventory, WorktreeInventory, WorktreePruneReport,
    WorktreeSlotStatus, discover_forgra_state_root,
};
use crate::github::{create_issue_from_backlog_item, real_github_api, sync_issues};
use crate::harness_adapters::HarnessAdapterMap;
use crate::labels::{
    add_labels, clear_labels, display_labels, normalize_labels, remove_labels, set_labels,
};
use crate::queue::{QueueItem, QueueStore, enqueue_task_pr, queue_recovery_detail_lines};
use crate::task_runner::{
    TaskOptions, TaskOutcome, TaskRunner, accept_plan_approval, answer_user_step, cleanup_task,
    cleanup_task_forced, cleanup_tasks_older_than, dismiss_plan_approval, reject_plan_approval,
};
use crate::workflows::built_in_registry;
use crate::workflows::types::WorkflowInput;

const ASK_WORKFLOW_ID: &str = "ask";
const ASK_STEP_ID: &str = "ask";

#[derive(Clone, Copy)]
struct MarkdownWorkflowCommand {
    workflow_id: &'static str,
    artifact_step_id: &'static str,
    artifact_description: &'static str,
}

const ASK_MARKDOWN_COMMAND: MarkdownWorkflowCommand = MarkdownWorkflowCommand {
    workflow_id: ASK_WORKFLOW_ID,
    artifact_step_id: ASK_STEP_ID,
    artifact_description: "answer artifact",
};

#[derive(Debug, Parser)]
#[command(
    name = "forgra",
    version,
    about = "Typed Rust workflow orchestrator for harness CLIs"
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    Tui,
    Doctor(DoctorArgs),
    Workflow {
        #[command(subcommand)]
        command: WorkflowCommand,
    },
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// Answer a question about the repository in one read-only Markdown step.
    Ask(AskArgs),
    Queue {
        #[command(subcommand)]
        command: QueueCommand,
    },
    Worktree {
        #[command(subcommand)]
        command: WorktreeCommand,
    },
    Github {
        #[command(subcommand)]
        command: GithubCommand,
    },
    Automation {
        #[command(subcommand)]
        command: AutomationCommand,
    },
}

#[derive(Debug, Subcommand)]
enum WorkflowCommand {
    List(JsonFlag),
}

#[derive(Debug, Subcommand)]
enum TaskCommand {
    Create(TaskRunArgs),
    Run(TaskRunArgs),
    Start(TaskStartArgs),
    Stop(TaskIdJsonArgs),
    ReleaseOrphan(TaskIdJsonArgs),
    Status(TaskIdJsonArgs),
    Show(TaskIdJsonArgs),
    Resume(ResumeArgs),
    Answer(AnswerArgs),
    RetryStep(RetryStepArgs),
    Label {
        #[command(subcommand)]
        command: LabelCommand,
    },
    Cleanup(CleanupArgs),
    Commit(TaskIdJsonArgs),
    Pr {
        #[command(subcommand)]
        command: TaskPrCommand,
    },
}

#[derive(Debug, Subcommand)]
enum TaskPrCommand {
    Create(TaskIdJsonArgs),
}

#[derive(Debug, Subcommand)]
enum QueueCommand {
    List(JsonFlag),
    Show(QueueItemJsonArgs),
    Retry(QueueItemJsonArgs),
    Confirm(QueueItemJsonArgs),
    Answer(QueueAnswerArgs),
    Cancel(QueueItemJsonArgs),
    Logs(QueueLogsArgs),
}

#[derive(Debug, Subcommand)]
enum WorktreeCommand {
    List(JsonFlag),
    Prune(WorktreePruneArgs),
}

#[derive(Debug, Subcommand)]
enum LabelCommand {
    Add(LabelEditArgs),
    Remove(LabelEditArgs),
    Set(LabelEditArgs),
    Clear(TaskIdJsonArgs),
}

#[derive(Debug, Subcommand)]
enum GithubCommand {
    Sync(JsonFlag),
    Issue {
        #[command(subcommand)]
        command: GithubIssueCommand,
    },
}

#[derive(Debug, Subcommand)]
enum GithubIssueCommand {
    Create(GithubIssueCreateArgs),
}

#[derive(Debug, Subcommand)]
enum AutomationCommand {
    Run(AutomationRunArgs),
    Status(JsonFlag),
    Reset(AutomationResetArgs),
    Unlock(AutomationUnlockArgs),
}

#[derive(Debug, Args)]
struct JsonFlag {
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct DoctorArgs {
    #[arg(long)]
    json: bool,
    #[arg(long)]
    verbose: bool,
}

#[derive(Debug, Args)]
struct TaskRunArgs {
    workflow_id: String,
    #[arg(long)]
    user_prompt: String,
    #[arg(long)]
    target: Utf8PathBuf,
    #[arg(long)]
    input_file: Option<Utf8PathBuf>,
    #[arg(long, default_value_t = 1)]
    jobs: usize,
    #[arg(long = "depends-on")]
    depends_on: Vec<Uuid>,
    #[arg(long = "label")]
    labels: Vec<String>,
    #[arg(long)]
    no_tracker: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct AskArgs {
    prompt: String,
    #[arg(long)]
    target: Option<Utf8PathBuf>,
    #[arg(long = "depends-on")]
    depends_on: Vec<Uuid>,
    #[arg(long = "label")]
    labels: Vec<String>,
    #[arg(long)]
    json: bool,
}

struct PreparedLaunch {
    workflow_id: String,
    input: WorkflowInput,
    jobs: usize,
    options: TaskOptions,
    json: bool,
}

impl PreparedLaunch {
    fn new(
        workflow_id: impl Into<String>,
        input: WorkflowInput,
        jobs: usize,
        depends_on: Vec<Uuid>,
        labels: Vec<String>,
        no_tracker: bool,
        json: bool,
    ) -> Result<Self> {
        let labels = normalize_labels(labels.iter().map(String::as_str))?;

        Ok(Self {
            workflow_id: workflow_id.into(),
            input,
            jobs,
            options: TaskOptions::default()
                .with_depends_on(depends_on)
                .with_labels(labels)
                .with_skip_tracker_creation(no_tracker),
            json,
        })
    }

    fn workflow_input(
        user_prompt: String,
        target: Utf8PathBuf,
        input: Option<Value>,
    ) -> WorkflowInput {
        WorkflowInput {
            user_prompt,
            target,
            input,
            image_attachments: Vec::new(),
        }
    }

    fn from_task_run_args(args: TaskRunArgs) -> Result<Self> {
        let input = args
            .input_file
            .as_ref()
            .map(read_json::<Value>)
            .transpose()?;

        Self::new(
            args.workflow_id,
            Self::workflow_input(args.user_prompt, args.target, input),
            args.jobs,
            args.depends_on,
            args.labels,
            args.no_tracker,
            args.json,
        )
    }

    fn from_markdown_workflow(
        prompt: String,
        target: Option<Utf8PathBuf>,
        depends_on: Vec<Uuid>,
        labels: Vec<String>,
        json: bool,
        command: MarkdownWorkflowCommand,
    ) -> Result<Self> {
        let target = target.unwrap_or(current_utf8_dir()?);

        Self::new(
            command.workflow_id,
            Self::workflow_input(prompt, target, None),
            1,
            depends_on,
            labels,
            false,
            json,
        )
    }
}

#[derive(Debug, Args)]
struct TaskStartArgs {
    #[arg(value_name = "TASK_ID")]
    task_id: Uuid,
    #[arg(long)]
    no_tracker: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct TaskIdJsonArgs {
    #[arg(value_name = "TASK_ID")]
    task_id: Uuid,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct ResumeArgs {
    #[command(flatten)]
    task: TaskIdJsonArgs,
    /// Prepare a saved extra-changes checkpoint without running the workflow.
    #[arg(long)]
    conflict_review_only: bool,
}

#[derive(Debug, Args)]
struct RetryStepArgs {
    #[arg(value_name = "TASK_ID")]
    task_id: Uuid,
    step_id: String,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct AnswerArgs {
    #[arg(value_name = "TASK_ID")]
    task_id: Uuid,
    step_id: String,
    #[arg(
        long,
        conflicts_with_all = ["answer_file", "accept", "reject", "reject_file", "dismiss"]
    )]
    answer_json: Option<String>,
    #[arg(long, conflicts_with_all = ["accept", "reject", "reject_file", "dismiss"])]
    answer_file: Option<Utf8PathBuf>,
    #[arg(long, conflicts_with_all = ["reject", "reject_file", "dismiss"])]
    accept: bool,
    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "",
        conflicts_with_all = ["reject_file", "dismiss"]
    )]
    reject: Option<String>,
    #[arg(long, conflicts_with = "dismiss")]
    reject_file: Option<Utf8PathBuf>,
    #[arg(long)]
    dismiss: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct CleanupArgs {
    #[arg(long, conflicts_with = "older_than")]
    task: Option<Uuid>,
    #[arg(long)]
    older_than: Option<String>,
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Args)]
struct QueueItemJsonArgs {
    item_id: Uuid,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct QueueAnswerArgs {
    item_id: Uuid,
    #[arg(required = true)]
    answer: Vec<String>,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct QueueLogsArgs {
    item_id: Uuid,
}

#[derive(Debug, Args)]
struct WorktreePruneArgs {
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct LabelEditArgs {
    #[arg(value_name = "TASK_ID")]
    task_id: Uuid,
    #[arg(required = true)]
    labels: Vec<String>,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct GithubIssueCreateArgs {
    #[arg(long = "backlog-id")]
    backlog_id: Uuid,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct AutomationRunArgs {
    #[arg(long)]
    once: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct AutomationResetArgs {
    #[arg(long)]
    rule: String,
    #[arg(long = "fire-key")]
    fire_key: Option<String>,
}

#[derive(Debug, Args)]
struct AutomationUnlockArgs {
    #[arg(long)]
    force: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Serialize)]
struct MarkdownCommandOutput {
    #[serde(rename = "task_id")]
    task_id: Uuid,
    status: TaskStatus,
    #[serde(rename = "task_dir")]
    task_dir: Utf8PathBuf,
    answer: Option<String>,
    artifact: Option<String>,
}

pub async fn run() -> Result<()> {
    run_from(Cli::parse()).await
}

async fn run_from(cli: Cli) -> Result<()> {
    run_from_with_tui(cli, crate::tui::run).await
}

async fn run_from_with_tui<F, Fut>(cli: Cli, tui_launcher: F) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<()>>,
{
    match cli.command {
        None => {
            if io::stdin().is_terminal() && io::stdout().is_terminal() {
                run_tui_with_crash_report(tui_launcher).await
            } else {
                print_help_and_exit();
            }
        }
        Some(Command::Tui) => run_tui_with_crash_report(tui_launcher).await,
        Some(Command::Doctor(args)) => {
            let temp_context = crate::repo_temp::ProbeTempContext::for_current_dir_existing_only();
            let mut report = run_doctor_with_options(DoctorOptions {
                verbose_identity: args.verbose,
                temp_context: Some(temp_context.clone()),
            });
            if let Some(entry) = report.harnesses.iter_mut().find(|h| h.name == "muse") {
                let detected = entry.clone();
                *entry = crate::muse::diagnose(detected, &temp_context).await;
            }
            print_value_or_text(args.json, &report, || format_report(&report))
        }
        Some(Command::Workflow { command }) => match command {
            WorkflowCommand::List(args) => {
                let registry = built_in_registry()?;
                let list = registry.list();
                print_value_or_text(args.json, &list, || {
                    list.iter()
                        .map(|workflow| format!("{}\t{}", workflow.id, workflow.description))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
        },
        Some(Command::Task { command }) => run_task_command(command).await,
        Some(Command::Ask(args)) => {
            run_markdown_workflow_command(
                args.prompt,
                args.target,
                args.depends_on,
                args.labels,
                args.json,
                ASK_MARKDOWN_COMMAND,
            )
            .await
        }
        Some(Command::Queue { command }) => run_queue_command(command),
        Some(Command::Worktree { command }) => run_worktree_command(command),
        Some(Command::Github { command }) => run_github_command(command),
        Some(Command::Automation { command }) => run_automation_command(command).await,
    }
}

async fn run_task_command(command: TaskCommand) -> Result<()> {
    match command {
        TaskCommand::Create(args) => create_task_command(args).await,
        TaskCommand::Run(args) => run_task_run_command(args).await,
        TaskCommand::Stop(args) => {
            crate::checkout_gate::stop(&current_state_base()?, args.task_id)?;
            print_value_or_text(args.json, &args.task_id, || {
                format!("Stopped task {}", args.task_id)
            })
        }
        TaskCommand::ReleaseOrphan(args) => {
            crate::checkout_gate::release_orphan(&current_state_base()?, args.task_id)?;
            print_value_or_text(args.json, &args.task_id, || {
                format!("Released orphan {}", args.task_id)
            })
        }
        TaskCommand::Start(args) => start_task_command(args).await,
        TaskCommand::Status(args) => {
            let metadata = read_task_metadata_from_cwd(args.task_id)?;
            print_value_or_text(args.json, &metadata, || {
                let mut text = format!(
                    "{}\t{}\t{:?}\t{}",
                    metadata.id, metadata.workflow_id, metadata.status, metadata.target
                );
                if let Some(step) = pending_step_id(&metadata) {
                    let _ = write!(text, "\tpending step {step}");
                }
                text
            })
        }
        TaskCommand::Show(args) => {
            let metadata = read_task_metadata_from_cwd(args.task_id)?;
            print_json(&metadata)
        }
        TaskCommand::Answer(args) => {
            let base = current_state_base()?;
            let json = args.json;
            let id = args.task_id;
            let outcome = answer_user_command(&base, args).await.map_err(|error| {
                if error.is::<crate::checkout_gate::Deferred>() {
                    error.context(format!(
                        "Answer saved. Resume later with forgra task resume {id}"
                    ))
                } else {
                    error
                }
            })?;
            print_outcome(json, &outcome)
        }
        TaskCommand::Resume(args) => {
            let base = current_state_base()?;
            if args.conflict_review_only {
                let outcome =
                    crate::task_runner::prepare_conflict_review_only(&base, args.task.task_id)?;
                return print_value_or_text(args.task.json, &outcome, || {
                    format_outcome_with_review(&outcome, true)
                });
            }
            let outcome = real_runner()?.resume(&base, args.task.task_id).await?;
            print_outcome(args.task.json, &outcome)
        }
        TaskCommand::RetryStep(args) => {
            let base = current_state_base()?;
            let runner = real_runner()?;
            let outcome = runner
                .retry_step(&base, args.task_id, &args.step_id)
                .await?;
            print_outcome(args.json, &outcome)
        }
        TaskCommand::Label { command } => run_label_command(command),
        TaskCommand::Cleanup(args) => {
            let base = current_state_base()?;
            let removed = cleanup(&base, args.task, args.older_than.as_deref(), args.force)?;
            println!("removed {removed} task(s)");
            Ok(())
        }
        TaskCommand::Commit(args) => {
            let base = current_state_base()?;
            let item_id = crate::queue::enqueue_task_commit(
                &base,
                args.task_id,
                crate::artifacts::FINAL_PATCH_SELECTOR,
            )?;
            print_value_or_text(args.json, &item_id, || {
                format!("queued task commit item {item_id}")
            })
        }
        TaskCommand::Pr { command } => run_task_pr_command(command),
    }
}

fn storage_base_from_task_dir(task_dir: &Utf8Path) -> Result<Utf8PathBuf> {
    let tasks_dir = task_dir
        .parent()
        .ok_or_else(|| anyhow!("task directory {task_dir} has no tasks parent"))?;
    let forgra_dir = tasks_dir
        .parent()
        .ok_or_else(|| anyhow!("task directory {task_dir} has no .forgra parent"))?;
    forgra_dir
        .parent()
        .map(Utf8Path::to_path_buf)
        .ok_or_else(|| anyhow!("task directory {task_dir} has no storage base parent"))
}

fn print_cli_tracker_warnings(warnings: &[String]) {
    for warning in warnings {
        let redacted = crate::log_redaction::redact_secrets(warning);
        if !redacted.trim().is_empty() {
            eprintln!("warning: {redacted}");
        }
    }
}

async fn run_local_tracker_create_inline(
    base: Utf8PathBuf,
    task_id: Uuid,
    clients: crate::connectors::TrackerClaimClients,
) -> Vec<String> {
    match tokio::task::spawn_blocking(move || {
        crate::connectors::create_tracker_issue_for_local_task(&base, task_id, &clients)
    })
    .await
    {
        Ok(Ok(outcome)) => outcome.redacted_warnings(),
        Ok(Err(error)) => vec![crate::log_redaction::redact_secrets(&format!("{error:#}"))],
        Err(error) => vec![crate::log_redaction::redact_secrets(&format!("{error:#}"))],
    }
}

async fn run_tracker_plan_sync_inline(
    base: Utf8PathBuf,
    task_id: Uuid,
    clients: crate::connectors::TrackerClaimClients,
) -> Vec<String> {
    match tokio::task::spawn_blocking(move || {
        crate::connectors::sync_approved_plan_to_remote_tracker(&base, task_id, &clients)
    })
    .await
    {
        Ok(warnings) => warnings,
        Err(error) => vec![crate::log_redaction::redact_secrets(&format!("{error:#}"))],
    }
}

async fn accept_plan_approval_and_sync_with_clients(
    cwd: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    clients: &crate::connectors::TrackerClaimClients,
) -> Result<(TaskOutcome, Vec<String>)> {
    let saved = accept_plan_approval(cwd, task_id, step_id)?;
    let warnings = if matches!(step_id, "plan" | "replan") {
        match storage_base_from_task_dir(&saved.task_dir) {
            Ok(repo_root) => {
                run_tracker_plan_sync_inline(repo_root, task_id, clients.clone()).await
            }
            Err(error) => vec![crate::log_redaction::redact_secrets(&format!("{error:#}"))],
        }
    } else {
        Vec::new()
    };
    Ok((saved, warnings))
}

async fn create_task_with_runner_and_clients(
    args: TaskRunArgs,
    runner: &TaskRunner,
    clients: &crate::connectors::TrackerClaimClients,
) -> Result<(TaskOutcome, bool, Vec<String>)> {
    let launch = PreparedLaunch::from_task_run_args(args)?;
    let skip_tracker = launch.options.skip_tracker_creation();
    let json = launch.json;
    let outcome = runner.create_pending_with_options(
        &launch.workflow_id,
        launch.input,
        launch.jobs,
        launch.options,
    )?;
    let warnings = if skip_tracker {
        Vec::new()
    } else {
        match storage_base_from_task_dir(&outcome.task_dir) {
            Ok(repo_root) => {
                run_local_tracker_create_inline(repo_root, outcome.task_id, clients.clone()).await
            }
            Err(error) => vec![crate::log_redaction::redact_secrets(&format!("{error:#}"))],
        }
    };
    Ok((outcome, json, warnings))
}

async fn create_task_command(args: TaskRunArgs) -> Result<()> {
    let runner = real_runner()?;
    let (outcome, json, warnings) = create_task_with_runner_and_clients(
        args,
        &runner,
        &crate::connectors::TrackerClaimClients::default(),
    )
    .await?;
    print_cli_tracker_warnings(&warnings);
    print_outcome(json, &outcome)
}

async fn run_task_run_with_runner_and_clients(
    args: TaskRunArgs,
    runner: &TaskRunner,
    clients: &crate::connectors::TrackerClaimClients,
    warnings: &mut Vec<String>,
) -> Result<(TaskOutcome, bool)> {
    let launch = PreparedLaunch::from_task_run_args(args)?;
    let skip_tracker = launch.options.skip_tracker_creation();
    let json = launch.json;
    let prepared = runner.prepare_start_with_storage_base(
        &launch.workflow_id,
        launch.input,
        launch.jobs,
        launch.options,
        None,
    )?;
    let repo_root = storage_base_from_task_dir(&prepared.task_dir)?;
    if !skip_tracker {
        warnings.extend(
            run_local_tracker_create_inline(repo_root.clone(), prepared.task_id, clients.clone())
                .await,
        );
    }
    if prepared.status == TaskStatus::Blocked {
        return Ok((prepared, json));
    }
    let control = crate::task_runner::TaskControl {
        tracker_clients: Some(clients.clone()),
        ..crate::task_runner::TaskControl::default()
    };
    let outcome = Box::pin(runner.start_prepared(&repo_root, prepared.task_id, control)).await?;
    Ok((outcome, json))
}

async fn run_task_run_command(args: TaskRunArgs) -> Result<()> {
    let runner = real_runner()?;
    let mut warnings = Vec::new();
    let result = run_task_run_with_runner_and_clients(
        args,
        &runner,
        &crate::connectors::TrackerClaimClients::default(),
        &mut warnings,
    )
    .await;
    print_cli_tracker_warnings(&warnings);
    let (outcome, json) = result?;
    print_outcome(json, &outcome)
}

enum StartTrackerHook {
    None,
    Claim(Box<crate::connectors::VerifiedTrackerClaim>),
    AutoCreate,
}

async fn start_task_with_runner_and_clients(
    base: &Utf8Path,
    args: &TaskStartArgs,
    runner: &TaskRunner,
    clients: &crate::connectors::TrackerClaimClients,
    warnings: &mut Vec<String>,
) -> Result<TaskOutcome> {
    let control = crate::task_runner::TaskControl {
        tracker_clients: Some(clients.clone()),
        ..crate::task_runner::TaskControl::default()
    };
    let hook = if args.no_tracker {
        StartTrackerHook::None
    } else {
        let metadata = ArtifactStore::find_from(base, args.task_id)?.read_metadata()?;
        if metadata.status == TaskStatus::Backlog
            && let Some(source) = metadata.tracker_source()
        {
            let verify_base = base.to_path_buf();
            let verify_source = source.clone();
            let verify_github = metadata.github_source.clone();
            let verify_clients = clients.clone();
            let check = tokio::task::spawn_blocking(move || {
                crate::connectors::verify_tracker_issue_in_backlog(
                    &verify_base,
                    &verify_source,
                    verify_github.as_ref(),
                    &verify_clients,
                )
            })
            .await
            .map_err(|error| anyhow!("backlog verification task panicked: {error}"))?;
            match check {
                Ok(crate::connectors::BacklogCheckOutcome::Ineligible { reason, snapshot }) => {
                    let _ = crate::connectors::update_backlog_item_remote_snapshot(
                        base,
                        args.task_id,
                        &snapshot,
                    );
                    bail!(
                        "{reason} Pass --no-tracker to start locally without updating the remote tracker."
                    );
                }
                Err(error) => {
                    let detail = crate::log_redaction::redact_secrets(&format!("{error:#}"));
                    bail!(
                        "Could not verify remote backlog status: {detail}. Pass --no-tracker to start locally without updating the remote tracker."
                    );
                }
                Ok(crate::connectors::BacklogCheckOutcome::Eligible(verified)) => {
                    StartTrackerHook::Claim(verified)
                }
                Ok(crate::connectors::BacklogCheckOutcome::Skipped { .. }) => {
                    StartTrackerHook::None
                }
            }
        } else if metadata.status == TaskStatus::Backlog
            && crate::connectors::task_eligible_for_auto_tracker_creation(&metadata)
        {
            StartTrackerHook::AutoCreate
        } else {
            StartTrackerHook::None
        }
    };

    match hook {
        StartTrackerHook::None => {
            Box::pin(runner.start_prepared(base, args.task_id, control)).await
        }
        StartTrackerHook::Claim(verified) => {
            let claim_base = base.to_path_buf();
            let claim_clients = clients.clone();
            let task_id = args.task_id;
            let verified = *verified;
            Box::pin(
                runner.start_prepared_with_after_queued(base, task_id, control, || async {
                    let claim_warnings = match tokio::task::spawn_blocking(move || {
                        crate::connectors::claim_verified_remote_issue(
                            &claim_base,
                            task_id,
                            verified,
                            &claim_clients,
                        )
                    })
                    .await
                    {
                        Ok(report) => report.warnings,
                        Err(error) => vec![crate::log_redaction::redact_secrets(&format!(
                            "Failed to claim remote issue: {error:#}"
                        ))],
                    };
                    warnings.extend(claim_warnings);
                }),
            )
            .await
        }
        StartTrackerHook::AutoCreate => {
            let create_base = base.to_path_buf();
            let create_clients = clients.clone();
            let task_id = args.task_id;
            Box::pin(
                runner.start_prepared_with_after_queued(base, task_id, control, || async {
                    warnings.extend(
                        run_local_tracker_create_inline(create_base, task_id, create_clients).await,
                    );
                }),
            )
            .await
        }
    }
}

async fn start_task_command(args: TaskStartArgs) -> Result<()> {
    let base = current_state_base()?;
    let runner = real_runner()?;
    let mut warnings = Vec::new();
    let result = start_task_with_runner_and_clients(
        &base,
        &args,
        &runner,
        &crate::connectors::TrackerClaimClients::default(),
        &mut warnings,
    )
    .await;
    print_cli_tracker_warnings(&warnings);
    let outcome = result?;
    print_outcome(args.json, &outcome)
}

async fn run_automation_command(command: AutomationCommand) -> Result<()> {
    let base = current_state_base()?;
    match command {
        AutomationCommand::Run(args) => {
            let report = run_automation(base, args.once).await?;
            print_value_or_text(args.json, &report, || format_automation_run_report(&report))
        }
        AutomationCommand::Status(args) => {
            let status = automation_status(&base)?;
            print_value_or_text(args.json, &status, || format_automation_status(&status))
        }
        AutomationCommand::Reset(args) => {
            reset_automation_state(&base, &args.rule, args.fire_key.as_deref())?;
            if let Some(fire_key) = args.fire_key {
                println!(
                    "reset automation fire key {fire_key} for rule {}",
                    args.rule
                );
            } else {
                println!("reset automation state for rule {}", args.rule);
            }
            Ok(())
        }
        AutomationCommand::Unlock(args) => {
            let status = unlock_automation_lock(&base, args.force)?;
            print_value_or_text(args.json, &status, || {
                format_automation_unlock_status(&status)
            })
        }
    }
}

fn run_github_command(command: GithubCommand) -> Result<()> {
    let base = current_state_base()?;
    match command {
        GithubCommand::Sync(args) => {
            let report = sync_issues(&base)?;
            print_value_or_text(args.json, &report, || {
                format!(
                    "github sync {}: imported {}, updated {}, auto-started {}",
                    report.status, report.imported, report.updated, report.auto_started
                )
            })
        }
        GithubCommand::Issue { command } => match command {
            GithubIssueCommand::Create(args) => {
                let api = real_github_api()?;
                let link = create_issue_from_backlog_item(&base, args.backlog_id, api.as_ref())?;
                print_value_or_text(args.json, &link, || {
                    format!(
                        "created GitHub issue #{} {}",
                        link.issue_number, link.issue_url
                    )
                })
            }
        },
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct PrCreateOutput {
    queue_item_id: Uuid,
    branch: Option<String>,
}

fn create_task_pr(base: &Utf8Path, task_id: Uuid) -> Result<PrCreateOutput> {
    let store = ArtifactStore::find_from(base, task_id)?;
    let metadata = store.read_metadata()?;
    let code_host = crate::connectors::default_code_host(base)?;
    let queue_item_id = enqueue_task_pr(
        base,
        task_id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        None,
        code_host.and_then(|code_host| code_host.config.base_branch),
    )?;
    let branch = crate::queue::valid_workflow_commit_subject(&store, &metadata)
        .map(|subject| crate::queue::generated_task_branch(&metadata, &subject));
    Ok(PrCreateOutput {
        queue_item_id,
        branch,
    })
}

fn format_pr_create_text(output: &PrCreateOutput) -> String {
    match &output.branch {
        Some(branch) => format!(
            "queued task PR item {} on branch {branch}",
            output.queue_item_id
        ),
        None => format!(
            "queued task PR item {} (branch will be derived from commit subject at delivery)",
            output.queue_item_id
        ),
    }
}

fn run_task_pr_command(command: TaskPrCommand) -> Result<()> {
    let base = current_state_base()?;
    match command {
        TaskPrCommand::Create(args) => {
            let output = create_task_pr(&base, args.task_id)?;
            print_value_or_text(args.json, &output, || format_pr_create_text(&output))
        }
    }
}

async fn run_markdown_workflow_command(
    prompt: String,
    target: Option<Utf8PathBuf>,
    depends_on: Vec<Uuid>,
    labels: Vec<String>,
    json: bool,
    command: MarkdownWorkflowCommand,
) -> Result<()> {
    let launch =
        PreparedLaunch::from_markdown_workflow(prompt, target, depends_on, labels, json, command)?;
    let runner = real_runner()?;
    let outcome = runner
        .start_controlled_with_options(
            &launch.workflow_id,
            launch.input,
            launch.jobs,
            crate::task_runner::TaskControl::default(),
            launch.options,
        )
        .await?;
    print_markdown_workflow_outcome(launch.json, &outcome, command)
}

fn run_label_command(command: LabelCommand) -> Result<()> {
    let base = current_state_base()?;
    let (json, metadata) = match command {
        LabelCommand::Add(args) => {
            let json = args.json;
            let metadata = ArtifactStore::find_from(&base, args.task_id)?
                .update_labels(|labels| add_labels(labels, args.labels))?;
            (json, metadata)
        }
        LabelCommand::Remove(args) => {
            let json = args.json;
            let metadata = ArtifactStore::find_from(&base, args.task_id)?
                .update_labels(|labels| remove_labels(labels, args.labels))?;
            (json, metadata)
        }
        LabelCommand::Set(args) => {
            let json = args.json;
            let metadata = ArtifactStore::find_from(&base, args.task_id)?
                .update_labels(|labels| set_labels(labels, args.labels))?;
            (json, metadata)
        }
        LabelCommand::Clear(args) => {
            let json = args.json;
            let metadata =
                ArtifactStore::find_from(&base, args.task_id)?.update_labels(|labels| {
                    clear_labels(labels);
                    Ok(())
                })?;
            (json, metadata)
        }
    };
    print_label_metadata(json, &metadata)
}

fn run_queue_command(command: QueueCommand) -> Result<()> {
    let base = current_state_base()?;
    let store = QueueStore::new(base);
    match command {
        QueueCommand::List(args) => {
            let items = store.list_items_for_cli()?;
            print_value_or_text(args.json, &items, || format_queue_items(&items))
        }
        QueueCommand::Show(args) => {
            let item = store.read_item(args.item_id)?;
            print_value_or_text(args.json, &item, || format_queue_item(&item))
        }
        QueueCommand::Retry(args) => {
            let item = store.retry_item(args.item_id)?;
            print_value_or_text(args.json, &item, || format!("queued retry for {}", item.id))
        }
        QueueCommand::Confirm(args) => {
            let item = store.confirm_item(args.item_id)?;
            print_value_or_text(args.json, &item, || format!("confirmed {}", item.id))
        }
        QueueCommand::Answer(args) => {
            let item = store.answer_conflict_question(args.item_id, &args.answer.join(" "))?;
            print_value_or_text(args.json, &item, || {
                format!("answered conflict question for {}", item.id)
            })
        }
        QueueCommand::Cancel(args) => {
            let item = store.cancel_item(args.item_id)?;
            print_value_or_text(args.json, &item, || format!("cancelled {}", item.id))
        }
        QueueCommand::Logs(args) => {
            print!("{}", store.read_logs(args.item_id)?);
            Ok(())
        }
    }
}

fn run_worktree_command(command: WorktreeCommand) -> Result<()> {
    let base = current_state_base()?;
    let repo = GitRepo::require(&base)?;
    match command {
        WorktreeCommand::List(args) => {
            let inventory = repo.worktree_inventory(true)?;
            print_value_or_text(args.json, &inventory, || {
                format_worktree_inventory(&inventory)
            })
        }
        WorktreeCommand::Prune(args) => {
            let report = repo.prune_idle_pooled_worktrees(args.dry_run)?;
            print_value_or_text(args.json, &report, || format_worktree_prune_report(&report))
        }
    }
}

async fn run_tui_with_crash_report<F, Fut>(tui_launcher: F) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let result = tui_launcher().await;
    if let Err(error) = &result {
        crate::crash::report_tui_error(error);
    }
    result
}

fn print_help_and_exit() -> ! {
    let mut command = Cli::command();
    let _ = command.write_help(&mut io::stderr());
    let _ = writeln!(io::stderr());
    process::exit(2);
}

fn print_outcome(json: bool, outcome: &TaskOutcome) -> Result<()> {
    if json && let Some(step) = outcome_pending_step(outcome) {
        let mut payload = serde_json::to_value(outcome)?;
        payload["pending_step_id"] = step.into();
        return print_json(&payload);
    }
    print_value_or_text(json, outcome, || format_outcome_text(outcome))
}

fn pending_step_id(metadata: &TaskMetadata) -> Option<&str> {
    metadata
        .steps
        .iter()
        .find(|s| {
            s.status == crate::artifacts::StepStatus::WaitingForUser && s.pending_question.is_some()
        })
        .map(|s| s.id.as_str())
}

fn outcome_pending_step(outcome: &TaskOutcome) -> Option<String> {
    if outcome.status != crate::artifacts::TaskStatus::WaitingForUser {
        return None;
    }
    let metadata = read_json::<TaskMetadata>(task_metadata_path(&outcome.task_dir)).ok()?;
    pending_step_id(&metadata).map(str::to_owned)
}

fn print_label_metadata(json: bool, metadata: &TaskMetadata) -> Result<()> {
    print_value_or_text(json, metadata, || {
        format!(
            "task {} labels: {}",
            metadata.id,
            display_labels(&metadata.labels)
        )
    })
}

fn format_outcome_text(outcome: &TaskOutcome) -> String {
    format_outcome_with_review(outcome, false)
}

fn format_outcome_with_review(outcome: &TaskOutcome, include_dismissed: bool) -> String {
    let mut text = format!(
        "{}\t{:?}\t{}",
        outcome.task_id, outcome.status, outcome.task_dir
    );
    if (outcome.status == crate::artifacts::TaskStatus::WaitingForUser || include_dismissed)
        && let Ok(metadata) = read_json::<TaskMetadata>(task_metadata_path(&outcome.task_dir))
        && metadata.status == outcome.status
        && let Some(step) =
            crate::task_runner::pending_conflict_checkpoint(&outcome.task_dir, &metadata)
        && let Ok(review) =
            crate::task_runner::conflict_review_text(&outcome.task_dir, &metadata, step)
    {
        let _ = write!(
            text,
            "\nReview Extra Changes\n{review}\nforgra task answer {} {} --accept | --reject [feedback] | --dismiss",
            outcome.task_id, step
        );
    }
    if let Some(step) = outcome_pending_step(outcome) {
        let _ = write!(text, "\npending step {step}");
    }
    for warning in task_outcome_warnings(outcome) {
        let _ = write!(text, "\nwarning: {warning}");
    }
    text
}

fn task_outcome_warnings(outcome: &TaskOutcome) -> Vec<String> {
    let path = task_metadata_path(&outcome.task_dir);
    read_json::<TaskMetadata>(&path)
        .map(|metadata| {
            metadata
                .steps
                .into_iter()
                .flat_map(|step| step.warnings)
                .collect()
        })
        .unwrap_or_default()
}

fn print_markdown_workflow_outcome(
    json: bool,
    outcome: &TaskOutcome,
    command: MarkdownWorkflowCommand,
) -> Result<()> {
    let output = markdown_workflow_output_payload(outcome, command)?;
    if json {
        return print_json(&output);
    }
    if let Some(answer) = output.answer {
        println!("{answer}");
    } else {
        println!("{}", format_outcome_text(outcome));
    }
    Ok(())
}

fn markdown_workflow_output_payload(
    outcome: &TaskOutcome,
    command: MarkdownWorkflowCommand,
) -> Result<MarkdownCommandOutput> {
    let artifact = completed_markdown_workflow_artifact(outcome, command)?;
    let (answer, artifact) = artifact
        .map(|(answer, artifact)| (Some(answer), Some(artifact)))
        .unwrap_or((None, None));

    Ok(MarkdownCommandOutput {
        task_id: outcome.task_id,
        status: outcome.status,
        task_dir: outcome.task_dir.clone(),
        answer,
        artifact,
    })
}

fn completed_markdown_workflow_artifact(
    outcome: &TaskOutcome,
    command: MarkdownWorkflowCommand,
) -> Result<Option<(String, String)>> {
    if outcome.status != TaskStatus::Completed {
        return Ok(None);
    }

    let metadata: TaskMetadata = read_json(task_metadata_path(&outcome.task_dir))?;
    let execution = metadata
        .latest_step_execution(command.artifact_step_id)
        .ok_or_else(|| {
            anyhow!(
                "completed {} task {} expected recorded {} execution",
                command.workflow_id,
                outcome.task_id,
                command.artifact_description,
            )
        })?;
    let relative = format!("{}/output.md", execution.execution_dir);
    let path = outcome.task_dir.join(&relative);
    let answer = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "completed {} task {} expected readable {} at {}",
            command.workflow_id, outcome.task_id, command.artifact_description, path
        )
    })?;
    Ok(Some((answer, relative)))
}

fn print_value_or_text<T, F>(json: bool, value: &T, text: F) -> Result<()>
where
    T: Serialize,
    F: FnOnce() -> String,
{
    if json {
        print_json(value)
    } else {
        println!("{}", text());
        Ok(())
    }
}

fn print_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn format_queue_items(items: &[QueueItem]) -> String {
    if items.is_empty() {
        return "queue is empty".to_owned();
    }
    items
        .iter()
        .map(format_queue_item_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_worktree_inventory(inventory: &WorktreeInventory) -> String {
    let mut lines = vec![format!(
        "worktrees: active {}, retained {}, idle {}, reclaimable {}",
        inventory.counts.active,
        inventory.counts.retained,
        inventory.counts.idle,
        format_bytes(inventory.idle_reclaimable_bytes.unwrap_or(0))
    )];
    if inventory.pooled_slots.is_empty() {
        lines.push("pooled slots: none".to_owned());
    } else {
        lines.push("pooled slots:".to_owned());
        lines.extend(inventory.pooled_slots.iter().map(format_pooled_slot_line));
    }
    if !inventory.task_worktrees.is_empty() {
        lines.push("per-task worktrees:".to_owned());
        lines.extend(inventory.task_worktrees.iter().map(|worktree| {
            let task_status = worktree
                .task_status
                .map(|status| format!("{status:?}"))
                .unwrap_or_else(|| "unknown".to_owned());
            format!(
                "{}\t{}\t{}\t{}\t{}",
                status_label(worktree.status),
                task_status,
                worktree.task_id,
                worktree.step_id,
                worktree.path
            )
        }));
    }
    lines.join("\n")
}

fn format_pooled_slot_line(slot: &PooledWorktreeSlotInventory) -> String {
    let size = slot
        .size_bytes
        .map(format_bytes)
        .unwrap_or_else(|| "-".to_owned());
    let owner = slot
        .metadata_owner
        .as_ref()
        .or(slot.lease_owner.as_ref())
        .map(|owner| format!("{}:{}", owner.task_id, owner.step_id))
        .unwrap_or_else(|| "-".to_owned());
    format!(
        "{}\t{}\t{}\t{}\t{}",
        status_label(slot.status),
        size,
        owner,
        slot.id,
        slot.path
    )
}

fn format_worktree_prune_report(report: &WorktreePruneReport) -> String {
    let action = if report.dry_run {
        "would prune"
    } else {
        "pruned"
    };
    let bytes_label = if report.dry_run {
        "reclaimable"
    } else {
        "reclaimed"
    };
    let mut lines = vec![format!(
        "{action} {} idle pooled worktree slot(s), {bytes_label} {}",
        report.slot_count,
        format_bytes(report.reclaimed_bytes)
    )];
    if report.failed_count > 0 {
        lines.push(format!(
            "blocked {} idle pooled worktree slot(s)",
            report.failed_count
        ));
        lines.extend(report.failures.iter().map(|failure| {
            format!(
                "blocked\t{}\t{}\t{}",
                failure.slot_id, failure.path, failure.error
            )
        }));
    }
    lines.join("\n")
}

fn status_label(status: WorktreeSlotStatus) -> &'static str {
    match status {
        WorktreeSlotStatus::Active => "active",
        WorktreeSlotStatus::Retained => "retained",
        WorktreeSlotStatus::Idle => "idle",
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0_usize;
    while value >= KIB && unit + 1 < UNITS.len() {
        value /= KIB;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn format_automation_run_report(report: &AutomationRunReport) -> String {
    if !report.enabled {
        return "automation disabled".to_owned();
    }
    let queue = report
        .queue
        .as_ref()
        .map(|queue| {
            if let Some(busy) = &queue.busy {
                format!("queue busy: {}", busy.diagnostic)
            } else if let Some(blocked) = &queue.blocked {
                format!("queue blocked by {} ({:?})", blocked.id, blocked.status)
            } else {
                format!("queue processed {}", queue.processed)
            }
        })
        .unwrap_or_else(|| "queue not run".to_owned());
    let mut text = format!(
        "automation evaluated: launched {}, skipped {}, errors {}; {}",
        report.launched,
        report.skipped.len(),
        report.errors.len(),
        queue
    );
    for warning in &report.warnings {
        let _ = write!(text, "\nwarning: {warning}");
    }
    text
}

fn format_automation_status(status: &AutomationStatusReport) -> String {
    let header = if status.enabled {
        format!(
            "automation enabled: {} rule(s), poll {}s, max active {}",
            status.rules.len(),
            status.poll_interval_seconds,
            status.max_active_tasks
        )
    } else {
        "automation disabled".to_owned()
    };
    let lock = format!("lock: {}", status.lock.diagnostic);
    if status.rules.is_empty() {
        return format!("{header}\n{lock}");
    }
    let rows = status
        .rules
        .iter()
        .map(|rule| {
            let next_due = rule
                .next_due
                .map(|value| value.to_string())
                .unwrap_or_else(|| "-".to_owned());
            let last_fire = rule.last_fire_key.as_deref().unwrap_or("-");
            let error = rule.last_error.as_deref().unwrap_or("-");
            format!(
                "{}\t{}\t{}\tnext={}\tlast={}\terror={}",
                rule.id,
                if rule.enabled { "enabled" } else { "disabled" },
                rule.trigger_kind,
                next_due,
                last_fire,
                error
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{header}\n{lock}\n{rows}")
}

fn format_automation_unlock_status(status: &AutomationLockStatus) -> String {
    match status.state {
        AutomationLockState::Stale => {
            format!("removed automation lock: {}", status.diagnostic)
        }
        AutomationLockState::Unlocked => {
            format!("automation lock unchanged: {}", status.diagnostic)
        }
        AutomationLockState::Active => {
            unreachable!("active automation lock cannot be successfully unlocked")
        }
    }
}

fn format_queue_item_line(item: &QueueItem) -> String {
    format!(
        "{}\t{:?}\t{:?}\t{}",
        item.id,
        item.status,
        item.phase,
        item.title()
    )
}

fn format_queue_item(item: &QueueItem) -> String {
    let mut lines = vec![
        format!("id: {}", item.id),
        format!("status: {:?}", item.status),
        format!("phase: {:?}", item.phase),
        format!("kind: {}", item.title()),
        format!("created: {}", item.created_at),
        format!("updated: {}", item.updated_at),
    ];
    if item.is_high_risk() {
        lines.push(format!("high_risk: confirmed={}", item.confirmed));
    }
    if let Some(message) = &item.generated_commit_message {
        lines.push(format!("commit_subject: {}", message.subject));
        if let Some(body) = &message.body {
            lines.push(format!("commit_body: {body}"));
        }
    }
    for warning in &item.warnings {
        lines.push(format!("warning: {warning}"));
    }
    if let Some(error) = &item.error {
        lines.push(format!("error: {error}"));
    }
    lines.extend(queue_recovery_detail_lines(item));
    lines.join("\n")
}

fn read_task_metadata_from_cwd(task_id: Uuid) -> Result<TaskMetadata> {
    let base = current_state_base()?;
    ArtifactStore::find_from(&base, task_id)?.read_metadata()
}

fn current_state_base() -> Result<Utf8PathBuf> {
    let cwd = current_utf8_dir()?;
    state_base_for_cwd(&cwd)
}

fn state_base_for_cwd(cwd: &Utf8Path) -> Result<Utf8PathBuf> {
    Ok(discover_forgra_state_root(cwd)?.unwrap_or_else(|| cwd.to_path_buf()))
}

fn read_answer_value(
    answer_json: Option<&str>,
    answer_file: Option<&Utf8PathBuf>,
) -> Result<Value> {
    match (answer_json, answer_file) {
        (Some(text), None) => serde_json::from_str(text).with_context(|| "parsing --answer-json"),
        (None, Some(path)) => read_json::<Value>(path).with_context(|| "reading --answer-file"),
        (None, None) => bail!("answer requires --answer-json or --answer-file"),
        (Some(_), Some(_)) => unreachable!("clap enforces conflicts_with"),
    }
}

async fn answer_user_command(cwd: &Utf8Path, args: AnswerArgs) -> Result<TaskOutcome> {
    let runner = real_runner()?;
    if args.accept {
        let (saved, warnings) = accept_plan_approval_and_sync_with_clients(
            cwd,
            args.task_id,
            &args.step_id,
            &crate::connectors::TrackerClaimClients::default(),
        )
        .await?;
        print_cli_tracker_warnings(&warnings);
        if crate::artifacts::ArtifactStore::find_from(cwd, args.task_id)?
            .read_metadata()?
            .in_plan_group()
        {
            return Ok(saved);
        }
        return runner.resume(cwd, args.task_id).await;
    }
    if let Some(feedback) = args.reject {
        let saved = reject_plan_approval(cwd, args.task_id, &args.step_id, &feedback)?;
        if crate::artifacts::ArtifactStore::find_from(cwd, args.task_id)?
            .read_metadata()?
            .in_plan_group()
        {
            return Ok(saved);
        }
        return runner.resume(cwd, args.task_id).await;
    }
    if let Some(path) = args.reject_file {
        let feedback = std::fs::read_to_string(&path)
            .with_context(|| format!("reading --reject-file {path}"))?;
        let saved = reject_plan_approval(cwd, args.task_id, &args.step_id, &feedback)?;
        if crate::artifacts::ArtifactStore::find_from(cwd, args.task_id)?
            .read_metadata()?
            .in_plan_group()
        {
            return Ok(saved);
        }
        return runner.resume(cwd, args.task_id).await;
    }
    if args.dismiss {
        return dismiss_plan_approval(cwd, args.task_id, &args.step_id);
    }

    let answer = read_answer_value(args.answer_json.as_deref(), args.answer_file.as_ref())?;
    answer_user_step(cwd, args.task_id, &args.step_id, answer)
}

fn real_runner() -> Result<TaskRunner> {
    Ok(TaskRunner::new(
        built_in_registry()?,
        HarnessAdapterMap::real(),
    ))
}

fn cleanup(
    base: &Utf8Path,
    task: Option<Uuid>,
    older_than: Option<&str>,
    force: bool,
) -> Result<usize> {
    match (task, older_than) {
        (Some(task), None) => {
            if force {
                cleanup_task_forced(base, task)?;
            } else {
                cleanup_task(base, task)?;
            }
            Ok(1)
        }
        (None, _) if force => bail!("cleanup --force requires --task"),
        (None, Some(age)) => {
            let cutoff = OffsetDateTime::now_utc()
                .checked_sub(parse_duration(age)?)
                .ok_or_else(|| anyhow!("duration '{age}' is out of range"))?;
            cleanup_tasks_older_than(base, cutoff)
        }
        _ => bail!("cleanup requires exactly one of --task or --older-than"),
    }
}

fn parse_duration(text: &str) -> Result<time::Duration> {
    let mut chars = text.chars();
    let seconds_per_unit = match chars.next_back() {
        Some('s') => 1,
        Some('m') => 60,
        Some('h') => 3_600,
        Some('d') => 86_400,
        Some(_) => bail!("duration must end in s, m, h, or d"),
        None => bail!("duration cannot be empty"),
    };
    let value: i64 = chars
        .as_str()
        .parse()
        .with_context(|| format!("invalid duration '{text}'"))?;
    if value <= 0 {
        bail!("duration must be positive");
    }
    value
        .checked_mul(seconds_per_unit)
        .map(time::Duration::seconds)
        .ok_or_else(|| anyhow!("duration '{text}' is out of range"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use crate::artifacts::{StepStatus, StepTaskMetadata, TaskKind};
    use crate::connectors::{TrackerItemSource, TrackerProvider};
    use crate::queue::{
        QueueCommitMessage, QueueItemKind, QueueItemSource, QueueItemStatus, QueuePhase,
        QueueStore, QueueTaskDeliveryDestination,
    };
    use crate::test_support::{temp_git_repo, temp_utf8_dir};
    use crate::workflows::types::{
        CommitMessage, FinalWorkflowResult, RunTestsResult, Step, StepMode, ToolSpec, WorkflowGraph,
    };

    static CLI_CWD_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn conflict_scope_review_only_is_exclusive_to_resume() {
        let id = Uuid::new_v4().to_string();
        let args = [
            "forgra",
            "task",
            "resume",
            &id,
            "--conflict-review-only",
            "--json",
        ];
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(
            matches!(cli.command, Some(Command::Task{command:TaskCommand::Resume(args)}) if args.conflict_review_only && args.task.json && args.task.task_id.to_string()==id)
        );
        assert!(
            Cli::try_parse_from(["forgra", "task", "start", &id, "--conflict-review-only"])
                .is_err()
        );
    }

    #[test]
    fn trust_subcommand_is_unrecognized() {
        assert!(Cli::try_parse_from(["forgra", "trust", "codex"]).is_err());
        assert!(
            Cli::try_parse_from(["forgra", "trust", "jira-host", "https://jira.example.test"])
                .is_err()
        );
    }

    #[test]
    fn parses_cleanup_durations() {
        assert_eq!(parse_duration("30s").unwrap(), time::Duration::seconds(30));
        assert_eq!(parse_duration("15m").unwrap(), time::Duration::minutes(15));
        assert_eq!(parse_duration("4h").unwrap(), time::Duration::hours(4));
        assert_eq!(parse_duration("2d").unwrap(), time::Duration::days(2));
        assert!(parse_duration("").is_err());
        assert!(parse_duration("0s").is_err());
        assert!(parse_duration("-1d").is_err());
        assert!(parse_duration("xs").is_err());
        assert!(parse_duration("2ss").is_err());
        assert!(parse_duration("2weeks").is_err());
    }

    #[tokio::test]
    async fn tui_command_routes_to_launcher() {
        let cli = Cli::parse_from(["forgra", "tui"]);
        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let called_for_launcher = called.clone();
        run_from_with_tui(cli, move || async move {
            called_for_launcher.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();

        assert!(called.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn task_run_args_prepare_launch_state_for_create_and_run() {
        let (_temp, root) = temp_utf8_dir();
        let input_file = root.join("input.json");
        std::fs::write(&input_file, r#"{"ticket":42,"tags":["cli"]}"#).unwrap();
        let dependency = Uuid::new_v4();

        let launch = PreparedLaunch::from_task_run_args(TaskRunArgs {
            workflow_id: "plan_implement_review".to_owned(),
            user_prompt: "ship the change".to_owned(),
            target: root.clone(),
            input_file: Some(input_file),
            jobs: 3,
            depends_on: vec![dependency],
            labels: vec![
                " review ".to_owned(),
                "#Blocked".to_owned(),
                "REVIEW".to_owned(),
            ],
            no_tracker: false,
            json: true,
        })
        .unwrap();

        assert_eq!(launch.workflow_id, "plan_implement_review");
        assert_eq!(launch.input.user_prompt, "ship the change");
        assert_eq!(launch.input.target, root);
        assert_eq!(
            launch.input.input,
            Some(serde_json::json!({"ticket": 42, "tags": ["cli"]}))
        );
        assert!(launch.input.image_attachments.is_empty());
        assert_eq!(launch.jobs, 3);
        assert_eq!(launch.options.depends_on(), &[dependency]);
        assert_eq!(launch.options.labels(), &["review", "Blocked"]);
        assert!(launch.json);
    }

    #[test]
    fn markdown_launch_preparation_defaults_target_and_forces_single_job() {
        let (_temp, root) = temp_utf8_dir();
        let dependency = Uuid::new_v4();

        let launch = with_current_dir(&root, || {
            PreparedLaunch::from_markdown_workflow(
                "what changed?".to_owned(),
                None,
                vec![dependency],
                vec![" #Ask ".to_owned(), "ask".to_owned()],
                true,
                ASK_MARKDOWN_COMMAND,
            )
            .unwrap()
        });

        assert_eq!(launch.workflow_id, ASK_WORKFLOW_ID);
        assert_eq!(launch.input.user_prompt, "what changed?");
        assert_eq!(launch.input.target, root);
        assert_eq!(launch.input.input, None);
        assert!(launch.input.image_attachments.is_empty());
        assert_eq!(launch.jobs, 1);
        assert_eq!(launch.options.depends_on(), &[dependency]);
        assert_eq!(launch.options.labels(), &["Ask"]);
        assert!(launch.json);
    }

    #[test]
    fn creator_commands_parse_repeatable_dependencies() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let first_arg = first.to_string();
        let second_arg = second.to_string();

        let cli = Cli::parse_from([
            "forgra",
            "task",
            "run",
            "test",
            "--user-prompt",
            "task",
            "--target",
            ".",
            "--depends-on",
            first_arg.as_str(),
            "--depends-on",
            second_arg.as_str(),
        ]);
        match cli.command.unwrap() {
            Command::Task {
                command: TaskCommand::Run(args),
            } => assert_eq!(args.depends_on, vec![first, second]),
            other => panic!("expected task run command, got {other:?}"),
        }

        let cli = Cli::parse_from([
            "forgra",
            "ask",
            "question",
            "--depends-on",
            first_arg.as_str(),
        ]);
        match cli.command.unwrap() {
            Command::Ask(args) => assert_eq!(args.depends_on, vec![first]),
            other => panic!("expected ask command, got {other:?}"),
        }
    }

    #[test]
    fn creator_commands_parse_repeatable_labels() {
        let cli = Cli::parse_from([
            "forgra",
            "task",
            "run",
            "test",
            "--user-prompt",
            "task",
            "--target",
            ".",
            "--label",
            "review",
            "--label",
            "blocked",
        ]);
        match cli.command.unwrap() {
            Command::Task {
                command: TaskCommand::Run(args),
            } => assert_eq!(args.labels, vec!["review", "blocked"]),
            other => panic!("expected task run command, got {other:?}"),
        }

        let cli = Cli::parse_from(["forgra", "ask", "question", "--label", "review"]);
        match cli.command.unwrap() {
            Command::Ask(args) => assert_eq!(args.labels, vec!["review"]),
            other => panic!("expected ask command, got {other:?}"),
        }
    }

    #[test]
    fn removed_task_migration_commands_are_unknown() {
        for name in ["checks", "tests"] {
            let args = [
                "forgra",
                "task",
                name,
                "migrate",
                "--all-unfinished",
                "--from-queue-config",
                "--reset",
                "--requeue",
            ];
            for extra in [vec![], vec!["--apply", "--json"]] {
                let error = Cli::try_parse_from(args.into_iter().chain(extra))
                    .expect_err("removed task checks command should be rejected");
                assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
            }

            let help = Cli::command()
                .try_get_matches_from(["forgra", "task", "--help"])
                .expect_err("task help exits after rendering")
                .to_string();
            assert!(help.contains("retry-step"));
            assert!(!help.contains(name));
        }
    }

    #[test]
    fn removed_workflow_commands_are_unknown() {
        for command in ["validate", "generate", "accept"] {
            let error = Cli::try_parse_from(["forgra", "workflow", command])
                .expect_err("removed workflow command should be rejected");
            assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
        }

        let help = Cli::command()
            .try_get_matches_from(["forgra", "workflow", "--help"])
            .expect_err("workflow help exits after rendering")
            .to_string();
        assert!(help.contains("list"));
        assert!(!help.contains("validate"));
        assert!(!help.contains("generate"));
        assert!(!help.contains("accept"));
    }

    #[test]
    fn state_base_for_cwd_uses_git_root_for_nested_directories() {
        let (_temp, root) = temp_git_repo();
        let nested = root.join("crates").join("app");
        std::fs::create_dir_all(&nested).unwrap();
        let repo_root = GitRepo::require(&root).unwrap().root;

        assert_eq!(state_base_for_cwd(&nested).unwrap(), repo_root);
    }

    #[test]
    fn state_base_for_cwd_falls_back_to_non_git_cwd() {
        let (_temp, root) = temp_utf8_dir();

        assert_eq!(state_base_for_cwd(&root).unwrap(), root);
    }

    #[test]
    fn read_answer_value_accepts_json_and_file_and_rejects_missing_input() {
        let (_temp, root) = temp_utf8_dir();
        let answer_file = root.join("answer.json");
        std::fs::write(&answer_file, r#"{"ok":true}"#).unwrap();

        assert_eq!(
            read_answer_value(Some(r#"{"inline":1}"#), None).unwrap()["inline"],
            1
        );
        assert_eq!(
            read_answer_value(None, Some(&answer_file)).unwrap()["ok"],
            true
        );
        assert!(
            read_answer_value(None, None)
                .unwrap_err()
                .to_string()
                .contains("answer requires")
        );
        assert!(
            read_answer_value(Some("{"), None)
                .unwrap_err()
                .to_string()
                .contains("parsing --answer-json")
        );
        assert!(
            std::panic::catch_unwind(|| read_answer_value(Some("{}"), Some(&answer_file))).is_err()
        );
    }

    #[test]
    fn print_outcome_formats_text_and_json() {
        let outcome = TaskOutcome {
            task_id: Uuid::nil(),
            status: TaskStatus::Completed,
            task_dir: Utf8PathBuf::from("tasks/00000000-0000-0000-0000-000000000000"),
        };

        print_outcome(false, &outcome).unwrap();
        print_outcome(true, &outcome).unwrap();
    }

    #[test]
    fn format_outcome_text_appends_metadata_warnings_without_changing_json_shape() {
        let (_temp, root) = temp_utf8_dir();
        let step = crate::workflows::types::Step::tool::<crate::workflows::types::RunTestsResult>(
            "tests",
            crate::workflows::types::ToolSpec::RunTests { commands: vec![] },
            Vec::new(),
            crate::workflows::types::StepMode::ReadOnly,
        )
        .unwrap();
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.clone(),
            None,
            crate::artifacts::TaskKind::Workflow,
            1,
        );
        metadata.status = TaskStatus::Completed;
        metadata.steps = vec![crate::artifacts::StepTaskMetadata::pending(&step)];
        metadata.steps[0]
            .warnings
            .push("read-only step changed files".to_owned());
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let outcome = TaskOutcome {
            task_id: metadata.id,
            status: metadata.status,
            task_dir: store.root().to_path_buf(),
        };

        assert!(format_outcome_text(&outcome).contains("\nwarning: read-only step changed files"));
        assert_eq!(
            serde_json::to_value(&outcome).unwrap(),
            serde_json::json!({
                "task_id": metadata.id,
                "status": "completed",
                "task_dir": store.root()
            })
        );
    }

    #[test]
    fn automation_run_report_formats_queue_busy_as_queue_state() {
        let report = AutomationRunReport {
            enabled: true,
            evaluated_at: OffsetDateTime::now_utc(),
            poll_interval_seconds: 30,
            max_active_tasks: 1,
            launched: 0,
            launched_tasks: Vec::new(),
            skipped: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            queue: Some(crate::queue::QueueDrainReport {
                processed: 0,
                blocked: None,
                busy: Some(crate::queue::QueueDrainBusy {
                    lock_path: Utf8PathBuf::from(".forgra/queue/drain.lock"),
                    pid: Some(123),
                    started_at: None,
                    age: Some("1s".to_owned()),
                    diagnostic: "pid 123, age 1s".to_owned(),
                }),
                reworked_task_ids: Vec::new(),
                warnings: Vec::new(),
            }),
        };

        let formatted = format_automation_run_report(&report);

        assert!(formatted.contains("errors 0"));
        assert!(formatted.contains("queue busy: pid 123, age 1s"));
    }

    #[test]
    fn disabled_automation_run_report_keeps_plain_text_stable() {
        let report = AutomationRunReport {
            enabled: false,
            evaluated_at: OffsetDateTime::now_utc(),
            poll_interval_seconds: 37,
            max_active_tasks: 7,
            launched: 0,
            launched_tasks: Vec::new(),
            skipped: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            queue: None,
        };

        assert_eq!(format_automation_run_report(&report), "automation disabled");
    }

    #[test]
    fn task_commit_cli_rejects_missing_and_patchless_tasks_without_queue_items() {
        let (_temp, root) = temp_utf8_dir();
        let missing = Uuid::new_v4();

        let missing_error = with_current_dir(&root, || {
            block_on_cli(run_task_command(TaskCommand::Commit(TaskIdJsonArgs {
                task_id: missing,
                json: false,
            })))
            .unwrap_err()
        });

        assert!(format!("{missing_error:#}").contains("missing"));
        assert!(
            QueueStore::new(root.clone())
                .list_items()
                .unwrap()
                .is_empty()
        );

        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        ArtifactStore::create(&root, &metadata).unwrap();

        let patchless_error = with_current_dir(&root, || {
            block_on_cli(run_task_command(TaskCommand::Commit(TaskIdJsonArgs {
                task_id: metadata.id,
                json: false,
            })))
            .unwrap_err()
        });

        assert!(format!("{patchless_error:#}").contains("deliverable final.patch"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    #[test]
    fn task_pr_create_cli_rejects_missing_and_patchless_tasks_without_queue_items() {
        let (_temp, root) = temp_utf8_dir();
        let missing = Uuid::new_v4();

        let missing_error = with_current_dir(&root, || {
            run_task_pr_command(TaskPrCommand::Create(TaskIdJsonArgs {
                task_id: missing,
                json: false,
            }))
            .unwrap_err()
        });

        assert!(format!("{missing_error:#}").contains("not found"));
        assert!(
            QueueStore::new(root.clone())
                .list_items()
                .unwrap()
                .is_empty()
        );

        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = TaskStatus::Completed;
        ArtifactStore::create(&root, &metadata).unwrap();

        let patchless_error = with_current_dir(&root, || {
            run_task_pr_command(TaskPrCommand::Create(TaskIdJsonArgs {
                task_id: metadata.id,
                json: false,
            }))
            .unwrap_err()
        });

        assert!(format!("{patchless_error:#}").contains("deliverable final.patch"));
        assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    }

    enum PrCreateCommitArtifact<'a> {
        None,
        Git(&'a str),
        FinalizeResult(&'a str),
        SubtaskGroup,
    }

    fn pr_create_task_fixture(
        root: &Utf8Path,
        artifact: PrCreateCommitArtifact<'_>,
        tracker_source: Option<TrackerItemSource>,
    ) -> (ArtifactStore, TaskMetadata) {
        let kind = match artifact {
            PrCreateCommitArtifact::SubtaskGroup => TaskKind::SubtaskGroup {
                title: "parent".to_owned(),
            },
            _ => TaskKind::Workflow,
        };
        let mut metadata = TaskMetadata::new(
            "workflow",
            root.to_path_buf(),
            Some(WorkflowInput {
                user_prompt: "Remote preamble must not slugify\nActual change".to_owned(),
                target: root.to_path_buf(),
                input: None,
                image_attachments: Vec::new(),
            }),
            kind,
            1,
        );
        metadata.status = TaskStatus::Completed;
        metadata.title = "Title must not slugify".to_owned();
        metadata.tracker_source = tracker_source;
        let store = ArtifactStore::create(root, &metadata).unwrap();
        std::fs::create_dir_all(store.final_patch_path().parent().unwrap()).unwrap();
        std::fs::write(
            store.final_patch_path(),
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();
        match artifact {
            PrCreateCommitArtifact::None | PrCreateCommitArtifact::SubtaskGroup => {}
            PrCreateCommitArtifact::Git(subject) => {
                let graph = WorkflowGraph::new(vec![
                    Step::tool::<RunTestsResult>(
                        "tests",
                        ToolSpec::RunTests { commands: vec![] },
                        Vec::new(),
                        StepMode::ReadOnly,
                    )
                    .unwrap(),
                    Step::git_tool(
                        "git",
                        "tests",
                        Vec::new(),
                        "Write the commit message.",
                        vec!["tests".to_owned()],
                        std::time::Duration::from_secs(15),
                    )
                    .unwrap(),
                ])
                .unwrap();
                let mut git_step = StepTaskMetadata::pending(graph.step("git").unwrap());
                git_step.artifact = Some("git-output.json".to_owned());
                git_step.status = StepStatus::Completed;
                git_step.attempts = 1;
                metadata.set_test_graph(graph);
                metadata.steps = vec![git_step];
                std::fs::write(
                    store.root().join("git-output.json"),
                    serde_json::json!({ "subject": subject, "body": null }).to_string(),
                )
                .unwrap();
            }
            PrCreateCommitArtifact::FinalizeResult(subject) => {
                let graph = WorkflowGraph::builder()
                    .steps(vec![
                        Step::tool::<serde_json::Value>(
                            "patch",
                            ToolSpec::CollectPatch,
                            Vec::new(),
                            StepMode::ReadOnly,
                        )
                        .unwrap(),
                        Step::tool::<CommitMessage>(
                            "commit",
                            ToolSpec::CollectPatch,
                            Vec::new(),
                            StepMode::ReadOnly,
                        )
                        .unwrap(),
                        Step::tool::<FinalWorkflowResult>(
                            "finalize",
                            ToolSpec::FinalizeResult {
                                patch_artifact: "patch".to_owned(),
                                commit_intent_artifact: "commit".to_owned(),
                                tests_artifact: None,
                                summary_artifact: None,
                            },
                            vec!["patch".to_owned(), "commit".to_owned()],
                            StepMode::ReadOnly,
                        )
                        .unwrap(),
                    ])
                    .final_step("finalize")
                    .build()
                    .unwrap();
                let mut final_step = StepTaskMetadata::pending(graph.step("finalize").unwrap());
                final_step.artifact = Some("finalize-output.json".to_owned());
                final_step.status = StepStatus::Completed;
                final_step.attempts = 1;
                metadata.set_test_graph(graph);
                metadata.steps = vec![final_step];
                std::fs::write(
                    store.root().join("finalize-output.json"),
                    serde_json::json!({
                        "changed_files": ["README.md"],
                        "patch_artifact": "final.patch",
                        "commit_message": { "subject": subject, "body": null },
                        "summary": "Done",
                        "test_summary": "Passed"
                    })
                    .to_string(),
                )
                .unwrap();
            }
        }
        store.replace_metadata(&metadata).unwrap();
        (store, metadata)
    }

    fn enqueued_pr_branch(root: &Utf8Path) -> Option<String> {
        let items = QueueStore::new(root.to_path_buf()).list_items().unwrap();
        let delivery = items
            .iter()
            .find(|item| matches!(item.kind, QueueItemKind::TaskDelivery { .. }))
            .expect("task delivery item");
        let QueueItemKind::TaskDelivery { destination, .. } = &delivery.kind else {
            panic!("expected task delivery item");
        };
        let QueueTaskDeliveryDestination::PullRequest { branch, .. } = destination else {
            panic!("expected pull request destination, got {destination:?}");
        };
        branch.clone()
    }

    #[test]
    fn task_pr_create_cli_defers_branch_and_reports_git_subject_proposal() {
        let linear = TrackerItemSource {
            connector_id: Some("linear-main".to_owned()),
            provider: TrackerProvider::Linear,
            remote_id: "issue-1".to_owned(),
            remote_key: "ENG-42".to_owned(),
            url: "https://linear.app/acme/issue/ENG-42".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };
        let cases = [
            (
                PrCreateCommitArtifact::Git("Fix the CLI branch"),
                None,
                Some("fix-the-cli-branch"),
            ),
            (
                PrCreateCommitArtifact::Git("Fix the CLI branch"),
                Some(linear),
                Some("fix-the-cli-branch"),
            ),
            (PrCreateCommitArtifact::Git("修正バグ"), None, None),
            (
                PrCreateCommitArtifact::FinalizeResult("Finalize branch slug"),
                None,
                Some("finalize-branch-slug"),
            ),
        ];

        for (artifact, tracker_source, expected_slug) in cases {
            let (_temp, root) = temp_git_repo();
            let (_store, metadata) = pr_create_task_fixture(&root, artifact, tracker_source);
            let expected_branch = match (&metadata.tracker_source, expected_slug) {
                (Some(_), Some(slug)) => format!("forgra/linear-eng-42-{slug}"),
                (Some(_), None) => "forgra/linear-eng-42".to_owned(),
                (None, Some(slug)) => {
                    format!("forgra/task-{}-{slug}", &metadata.id.to_string()[..8])
                }
                (None, None) => format!("forgra/task-{}", &metadata.id.to_string()[..8]),
            };

            let output = create_task_pr(&root, metadata.id).unwrap();

            assert_eq!(enqueued_pr_branch(&root), None);
            assert_eq!(output.branch.as_deref(), Some(expected_branch.as_str()));
            assert_eq!(
                serde_json::to_value(&output).unwrap(),
                serde_json::json!({
                    "queue_item_id": output.queue_item_id,
                    "branch": expected_branch,
                })
            );
            assert_eq!(
                format_pr_create_text(&output),
                format!(
                    "queued task PR item {} on branch {expected_branch}",
                    output.queue_item_id
                )
            );
            // Exercise the CLI command entrypoint; deduplication keeps the deferred branch.
            with_current_dir(&root, || {
                run_task_pr_command(TaskPrCommand::Create(TaskIdJsonArgs {
                    task_id: metadata.id,
                    json: false,
                }))
                .unwrap()
            });
            assert_eq!(enqueued_pr_branch(&root), None);
        }
    }

    #[test]
    fn task_pr_create_cli_defers_branch_without_valid_commit_message() {
        for artifact in [
            PrCreateCommitArtifact::None,
            PrCreateCommitArtifact::Git("Fix the CLI branch."),
            PrCreateCommitArtifact::SubtaskGroup,
        ] {
            let (_temp, root) = temp_git_repo();
            let (_store, metadata) = pr_create_task_fixture(&root, artifact, None);

            let output = create_task_pr(&root, metadata.id).unwrap();

            assert_eq!(enqueued_pr_branch(&root), None);
            assert_eq!(output.branch, None);
            assert_eq!(
                serde_json::to_value(&output).unwrap(),
                serde_json::json!({
                    "queue_item_id": output.queue_item_id,
                    "branch": serde_json::Value::Null,
                })
            );
            assert_eq!(
                format_pr_create_text(&output),
                format!(
                    "queued task PR item {} (branch will be derived from commit subject at delivery)",
                    output.queue_item_id
                )
            );
            with_current_dir(&root, || {
                run_task_pr_command(TaskPrCommand::Create(TaskIdJsonArgs {
                    task_id: metadata.id,
                    json: true,
                }))
                .unwrap()
            });
            assert_eq!(enqueued_pr_branch(&root), None);
        }
    }

    #[test]
    fn ask_outcome_formats_completed_answer_and_json_shape() {
        let (_temp, root) = temp_utf8_dir();
        let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        metadata.id = Uuid::nil();
        metadata.status = TaskStatus::Completed;
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        store.write_markdown_artifact("ask", "# Answer").unwrap();
        let task_dir = store.root().to_path_buf();
        let outcome = TaskOutcome {
            task_id: Uuid::nil(),
            status: TaskStatus::Completed,
            task_dir: task_dir.clone(),
        };

        let output = markdown_workflow_output_payload(&outcome, ASK_MARKDOWN_COMMAND).unwrap();
        assert_eq!(output.answer.as_deref(), Some("# Answer"));
        assert_eq!(output.artifact.as_deref(), Some("01-ask/output.md"));

        let value = serde_json::to_value(&output).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "task_id": "00000000-0000-0000-0000-000000000000",
                "status": "completed",
                "task_dir": task_dir,
                "answer": "# Answer",
                "artifact": "01-ask/output.md"
            })
        );
    }

    #[test]
    fn ask_outcome_formats_incomplete_tasks_like_task_outcomes() {
        let outcome = TaskOutcome {
            task_id: Uuid::nil(),
            status: TaskStatus::WaitingForUser,
            task_dir: Utf8PathBuf::from("tasks/00000000-0000-0000-0000-000000000000"),
        };

        assert_eq!(
            format_outcome_text(&outcome),
            "00000000-0000-0000-0000-000000000000\tWaitingForUser\ttasks/00000000-0000-0000-0000-000000000000"
        );
        let output = markdown_workflow_output_payload(&outcome, ASK_MARKDOWN_COMMAND).unwrap();
        assert!(output.answer.is_none());
        assert!(output.artifact.is_none());
        assert_eq!(
            serde_json::to_value(&output).unwrap()["answer"],
            serde_json::Value::Null
        );
        assert_eq!(
            serde_json::to_value(&output).unwrap()["artifact"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn completed_ask_outcome_errors_when_answer_artifact_is_missing() {
        let (_temp, root) = temp_utf8_dir();
        let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
        metadata.id = Uuid::nil();
        metadata.status = TaskStatus::Completed;
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let outcome = TaskOutcome {
            task_id: Uuid::nil(),
            status: TaskStatus::Completed,
            task_dir: store.root().to_path_buf(),
        };

        assert!(
            markdown_workflow_output_payload(&outcome, ASK_MARKDOWN_COMMAND)
                .unwrap_err()
                .to_string()
                .contains("expected recorded answer artifact execution")
        );
    }

    #[test]
    fn queue_item_formatting_covers_titles_risk_messages_warnings_and_errors() {
        let task_id = Uuid::new_v4();
        let mut item = queue_item(QueueItemKind::TaskDelivery {
            task_id,
            step: "review".to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        });
        assert!(format_queue_item_line(&item).contains(&format!("deliver task {task_id}")));
        assert!(format_queue_item(&item).contains("kind: deliver task"));

        item.kind = QueueItemKind::GitCommand {
            args: vec!["reset".to_owned(), "--hard".to_owned()],
            queue_commit: false,
            stage_all: false,
        };
        item.confirmed = true;
        item.generated_commit_message = Some(QueueCommitMessage {
            subject: "Subject".to_owned(),
            body: Some("Body".to_owned()),
        });
        item.warnings.push("careful".to_owned());
        item.error = Some("failed".to_owned());
        let formatted = format_queue_item(&item);
        assert!(formatted.contains("high_risk: confirmed=true"));
        assert!(formatted.contains("commit_subject: Subject"));
        assert!(formatted.contains("commit_body: Body"));
        assert!(formatted.contains("warning: careful"));
        assert!(formatted.contains("error: failed"));

        assert_eq!(format_queue_items(&[]), "queue is empty");
        assert!(format_queue_items(&[item.clone()]).contains("reset --hard"));

        item.kind = QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: true,
            stage_all: false,
        };
        assert!(item.title().starts_with("git+commit"));
        item.kind = QueueItemKind::GitCommand {
            args: vec!["commit".to_owned()],
            queue_commit: false,
            stage_all: true,
        };
        assert!(item.title().starts_with("git+stage"));
        item.kind = QueueItemKind::SelectedPathsCommit {
            paths: vec!["a".to_owned(), "b".to_owned()],
        };
        assert_eq!(item.title(), "commit 2 selected path(s)");
        item.kind = QueueItemKind::RemoteSync {
            reason: "before tests".to_owned(),
            allow_dirty: true,
        };
        assert_eq!(item.title(), "remote sync");
    }

    #[test]
    fn cleanup_rejects_a_task_with_an_age_filter() {
        let task = Uuid::new_v4().to_string();
        let args = [
            "forgra",
            "task",
            "cleanup",
            "--task",
            &task,
            "--older-than",
            "1d",
        ];
        for force in [None, Some("--force")] {
            let error = Cli::try_parse_from(args.into_iter().chain(force)).unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
        }
    }

    #[test]
    fn cleanup_rejects_out_of_range_ages() {
        let (_temp, root) = temp_utf8_dir();
        for age in ["9223372036854775807s", "9223372036854775807d"] {
            assert!(cleanup(&root, None, Some(age), false).is_err());
        }
    }

    #[test]
    fn cleanup_requires_a_specific_mode() {
        let (_temp, root) = temp_utf8_dir();

        assert!(
            cleanup(&root, None, None, false)
                .unwrap_err()
                .to_string()
                .contains("--task or --older-than")
        );
        assert!(
            cleanup(&root, None, Some("1d"), true)
                .unwrap_err()
                .to_string()
                .contains("--force requires --task")
        );
        assert_eq!(cleanup(&root, None, Some("1d"), false).unwrap(), 0);
    }

    fn with_current_dir<T>(dir: &Utf8Path, f: impl FnOnce() -> T) -> T {
        let _guard = CLI_CWD_LOCK.lock().expect("cli cwd lock");
        let previous = std::env::current_dir().expect("current directory");
        std::env::set_current_dir(dir).expect("set test current directory");
        let result = f();
        std::env::set_current_dir(previous).expect("restore test current directory");
        result
    }

    fn block_on_cli<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime")
            .block_on(future)
    }

    fn queue_item(kind: QueueItemKind) -> QueueItem {
        let now = OffsetDateTime::now_utc();
        QueueItem {
            id: Uuid::new_v4(),
            kind,
            status: QueueItemStatus::Pending,
            phase: QueuePhase::Queued,
            source: QueueItemSource::User {
                label: "test".to_owned(),
            },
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

    #[test]
    fn cli_parses_no_tracker_on_create_run_and_start_only() {
        let id = Uuid::new_v4().to_string();
        let create = Cli::try_parse_from([
            "forgra",
            "task",
            "create",
            "plan_implement_review",
            "--user-prompt",
            "do work",
            "--target",
            ".",
            "--no-tracker",
        ])
        .unwrap();
        assert!(matches!(
            create.command,
            Some(Command::Task {
                command: TaskCommand::Create(args)
            }) if args.no_tracker
        ));

        let run = Cli::try_parse_from([
            "forgra",
            "task",
            "run",
            "plan_implement_review",
            "--user-prompt",
            "do work",
            "--target",
            ".",
            "--no-tracker",
        ])
        .unwrap();
        assert!(matches!(
            run.command,
            Some(Command::Task {
                command: TaskCommand::Run(args)
            }) if args.no_tracker
        ));

        let start = Cli::try_parse_from(["forgra", "task", "start", &id, "--no-tracker"]).unwrap();
        assert!(matches!(
            start.command,
            Some(Command::Task {
                command: TaskCommand::Start(args)
            }) if args.no_tracker
        ));

        assert!(Cli::try_parse_from(["forgra", "ask", "question", "--no-tracker"]).is_err());
    }

    #[tokio::test]
    async fn cli_task_create_run_and_start_tracker_lifecycle_and_no_tracker_flag() {
        use crate::connectors::{
            ConnectorConfig, CreateLinearIssueRequest, LinearApi, LinearIssue, LinearIssueLabel,
            LinearTeam, LinearTeamWorkflowState, LinearUser, LinearWorkflowState,
            TrackerClaimClients, TrackerConnectorConfig, UpdateLinearIssueRequest,
            save_connector_config,
        };
        use crate::harness_adapters::{FakeAction, FakeHarnessAdapter};
        use crate::workflows::types::HarnessKind;
        use std::collections::BTreeMap;
        use std::sync::Arc;

        #[derive(Default)]
        struct CliMockLinearApi {
            issue: Mutex<Option<LinearIssue>>,
            viewer_err: Mutex<Option<String>>,
            created: Mutex<Vec<CreateLinearIssueRequest>>,
            updated: Mutex<Vec<UpdateLinearIssueRequest>>,
            next_num: std::sync::atomic::AtomicU64,
        }

        impl LinearApi for CliMockLinearApi {
            fn viewer(&self) -> Result<LinearUser> {
                if let Some(err) = self.viewer_err.lock().unwrap().clone() {
                    bail!("{err}");
                }
                Ok(LinearUser {
                    id: "u-cli".to_owned(),
                    name: Some("CliUser".to_owned()),
                    email: None,
                })
            }
            fn get_issue(&self, issue_id: &str) -> Result<LinearIssue> {
                if let Some(issue) = self.issue.lock().unwrap().clone() {
                    return Ok(issue);
                }
                Ok(LinearIssue {
                    id: issue_id.to_owned(),
                    identifier: "ENG-10".to_owned(),
                    title: "CLI issue".to_owned(),
                    description: None,
                    url: Some("https://linear.app/acme/issue/ENG-10".to_owned()),
                    labels: Vec::new(),
                    state: Some(LinearWorkflowState {
                        id: "st-backlog".to_owned(),
                        name: "Backlog".to_owned(),
                        state_type: "backlog".to_owned(),
                    }),
                    assignee: None,
                    team_id: Some("team-1".to_owned()),
                })
            }
            fn list_team_workflow_states(&self, _: &str) -> Result<Vec<LinearTeamWorkflowState>> {
                Ok(vec![LinearTeamWorkflowState {
                    id: "st-prog".to_owned(),
                    name: "In Progress".to_owned(),
                    state_type: "started".to_owned(),
                    position: Some(1.0),
                }])
            }
            fn update_issue(&self, req: &UpdateLinearIssueRequest) -> Result<LinearIssue> {
                self.updated.lock().unwrap().push(req.clone());
                Ok(LinearIssue {
                    id: req.issue_id.clone(),
                    identifier: "ENG-10".to_owned(),
                    title: "CLI issue".to_owned(),
                    description: None,
                    url: Some("https://linear.app/acme/issue/ENG-10".to_owned()),
                    labels: Vec::new(),
                    state: Some(LinearWorkflowState {
                        id: "st-prog".to_owned(),
                        name: "In Progress".to_owned(),
                        state_type: "started".to_owned(),
                    }),
                    assignee: Some(self.viewer()?),
                    team_id: Some("team-1".to_owned()),
                })
            }
            fn team_by_key_or_id(&self, _: &str) -> Result<LinearTeam> {
                Ok(LinearTeam {
                    id: "team-1".to_owned(),
                    key: Some("ENG".to_owned()),
                })
            }
            fn list_open_issues(&self, _: &str) -> Result<Vec<LinearIssue>> {
                Ok(Vec::new())
            }
            fn list_issue_labels(&self, _: &str) -> Result<Vec<LinearIssueLabel>> {
                Ok(vec![LinearIssueLabel {
                    id: "lbl-chore".to_owned(),
                    name: "chore".to_owned(),
                    color: None,
                    description: None,
                    is_group: false,
                    team_id: Some("team-1".to_owned()),
                }])
            }
            fn create_issue(&self, req: &CreateLinearIssueRequest) -> Result<LinearIssue> {
                self.created.lock().unwrap().push(req.clone());
                let n = self
                    .next_num
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 10;
                Ok(LinearIssue {
                    id: format!("lin-cli-{n}"),
                    identifier: format!("ENG-{n}"),
                    title: req.title.clone(),
                    description: Some(req.description.clone()),
                    url: Some(format!("https://linear.app/acme/issue/ENG-{n}")),
                    labels: Vec::new(),
                    state: Some(LinearWorkflowState {
                        id: "st-backlog".to_owned(),
                        name: "Backlog".to_owned(),
                        state_type: "backlog".to_owned(),
                    }),
                    assignee: None,
                    team_id: Some("team-1".to_owned()),
                })
            }
            fn create_comment(
                &self,
                _issue_id: &str,
                _body: &str,
            ) -> Result<crate::connectors::LinearComment> {
                bail!("unused")
            }
            fn update_comment(
                &self,
                _comment_id: &str,
                _body: &str,
            ) -> Result<Option<crate::connectors::LinearComment>> {
                bail!("unused")
            }
        }

        let (_temp, root) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&root, false).unwrap();
        let mut cfg = ConnectorConfig::default();
        cfg.trackers.insert(
            "linear".to_owned(),
            TrackerConnectorConfig {
                enabled: true,
                provider: TrackerProvider::Linear,
                sync_interval_minutes: 15,
                default_workflow_id: "plan_implement_review".to_owned(),
                auto_start_label: None,
                claim_on_start: true,
                create_for_local_tasks: true,
                backlog_statuses: Vec::new(),
                in_progress_status: None,
                backlog_label: None,
                in_progress_label: None,
                repo: None,
                team: Some("ENG".to_owned()),
                team_id: None,
                default_issue_create_labels: Vec::new(),
                default_create_labels: Vec::new(),
                site_url: None,
                project_key: None,
                sync_jql: None,
                issue_type: None,
                create_fields: BTreeMap::new(),
            },
        );
        save_connector_config(&root, &cfg).unwrap();

        let make_runner = || {
            let fake = Arc::new(FakeHarnessAdapter::with_actions([(
                "plan".to_owned(),
                vec![FakeAction::text("# CLI Plan".to_owned())],
            )]));
            let mut adapters = HarnessAdapterMap::new();
            adapters.insert(HarnessKind::Codex, fake.clone());
            adapters.insert(HarnessKind::Antigravity, fake);
            TaskRunner::new(built_in_registry().unwrap(), adapters)
        };

        let api = Arc::new(CliMockLinearApi::default());
        let clients = TrackerClaimClients::default().with_linear(api.clone());

        // 1. `forgra task create` creates unclaimed issue; `forgra task start` verifies & claims.
        let (created, _, warnings) = create_task_with_runner_and_clients(
            TaskRunArgs {
                workflow_id: "plan_implement_review".to_owned(),
                user_prompt: "Create from CLI".to_owned(),
                target: root.clone(),
                input_file: None,
                jobs: 1,
                depends_on: Vec::new(),
                labels: vec!["chore".to_owned()],
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
        )
        .await
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let meta = ArtifactStore::open(&root, created.task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(meta.status, TaskStatus::Backlog);
        assert!(meta.tracker_source.as_ref().unwrap().locally_created);
        assert!(meta.tracker_claim.is_none());

        // Make remote issue Ineligible -> `forgra task start` refuses & updates cached snapshot!
        *api.issue.lock().unwrap() = Some(LinearIssue {
            id: meta.tracker_source.as_ref().unwrap().remote_id.clone(),
            identifier: "ENG-10".to_owned(),
            title: "Taken".to_owned(),
            description: None,
            url: Some("https://linear.app/acme/issue/ENG-10".to_owned()),
            labels: Vec::new(),
            state: Some(LinearWorkflowState {
                id: "st-prog".to_owned(),
                name: "In Progress".to_owned(),
                state_type: "started".to_owned(),
            }),
            assignee: Some(LinearUser {
                id: "u-other".to_owned(),
                name: Some("Bob".to_owned()),
                email: None,
            }),
            team_id: Some("team-1".to_owned()),
        });
        let mut warnings = Vec::new();
        let err = start_task_with_runner_and_clients(
            &root,
            &TaskStartArgs {
                task_id: created.task_id,
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut warnings,
        )
        .await
        .unwrap_err();
        assert!(format!("{err:#}").contains("--no-tracker"), "{err:#}");
        let refreshed = ArtifactStore::open(&root, created.task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert_eq!(refreshed.status, TaskStatus::Backlog);
        assert_eq!(
            refreshed
                .tracker_source
                .as_ref()
                .unwrap()
                .remote_status
                .as_deref(),
            Some("In Progress")
        );

        // Verification error also refuses unless --no-tracker is passed.
        *api.viewer_err.lock().unwrap() = Some("network offline".to_owned());
        warnings.clear();
        let err = start_task_with_runner_and_clients(
            &root,
            &TaskStartArgs {
                task_id: created.task_id,
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut warnings,
        )
        .await
        .unwrap_err();
        assert!(format!("{err:#}").contains("--no-tracker"), "{err:#}");

        // Restore eligible issue -> `forgra task start` succeeds and claims!
        *api.viewer_err.lock().unwrap() = None;
        *api.issue.lock().unwrap() = None;
        let mut start_warnings = Vec::new();
        let started = start_task_with_runner_and_clients(
            &root,
            &TaskStartArgs {
                task_id: created.task_id,
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut start_warnings,
        )
        .await
        .unwrap();
        assert!(start_warnings.is_empty(), "{start_warnings:?}");
        assert_eq!(started.status, TaskStatus::WaitingForUser);
        let started_meta = ArtifactStore::open(&root, created.task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert!(started_meta.tracker_claim.is_some());

        // 1b. A tracker-linked Backlog task with a Failed dependency transitions to Blocked on
        //     `forgra task start` without claiming the remote issue as In Progress.
        let (failed_dep, _, _) = create_task_with_runner_and_clients(
            TaskRunArgs {
                workflow_id: "plan_implement_review".to_owned(),
                user_prompt: "Failing dependency".to_owned(),
                target: root.clone(),
                input_file: None,
                jobs: 1,
                depends_on: Vec::new(),
                labels: vec!["chore".to_owned()],
                no_tracker: true,
                json: false,
            },
            &make_runner(),
            &clients,
        )
        .await
        .unwrap();
        {
            let dep_store = ArtifactStore::open(&root, failed_dep.task_id).unwrap();
            let mut dep_meta = dep_store.read_metadata().unwrap();
            dep_meta.set_status(TaskStatus::Failed);
            dep_store.replace_metadata(&dep_meta).unwrap();
        }
        let (blocked_backlog, _, _) = create_task_with_runner_and_clients(
            TaskRunArgs {
                workflow_id: "plan_implement_review".to_owned(),
                user_prompt: "Blocked by failed dep".to_owned(),
                target: root.clone(),
                input_file: None,
                jobs: 1,
                depends_on: vec![failed_dep.task_id],
                labels: vec!["chore".to_owned()],
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
        )
        .await
        .unwrap();
        let updates_before_blocked = api.updated.lock().unwrap().len();
        let mut blocked_warnings = Vec::new();
        let blocked_outcome = start_task_with_runner_and_clients(
            &root,
            &TaskStartArgs {
                task_id: blocked_backlog.task_id,
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut blocked_warnings,
        )
        .await
        .unwrap();
        assert_eq!(blocked_outcome.status, TaskStatus::Blocked);
        assert_eq!(
            api.updated.lock().unwrap().len(),
            updates_before_blocked,
            "immediately blocked Backlog task must not claim remote issue"
        );
        let blocked_meta = ArtifactStore::open(&root, blocked_backlog.task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert!(blocked_meta.tracker_claim.is_none());

        // 2. `forgra task create --no-tracker` persists opt-out so later `forgra task start`
        //    (without --no-tracker) still starts local-only!
        let created_before = api.created.lock().unwrap().len();
        let (opted_out, _, _) = create_task_with_runner_and_clients(
            TaskRunArgs {
                workflow_id: "plan_implement_review".to_owned(),
                user_prompt: "Local only task".to_owned(),
                target: root.clone(),
                input_file: None,
                jobs: 1,
                depends_on: Vec::new(),
                labels: vec!["chore".to_owned()],
                no_tracker: true,
                json: false,
            },
            &make_runner(),
            &clients,
        )
        .await
        .unwrap();
        assert_eq!(api.created.lock().unwrap().len(), created_before);
        let started_opt_out = start_task_with_runner_and_clients(
            &root,
            &TaskStartArgs {
                task_id: opted_out.task_id,
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(started_opt_out.status, TaskStatus::WaitingForUser);
        assert_eq!(api.created.lock().unwrap().len(), created_before);

        // 3. `forgra task start --no-tracker` on ineligible tracker Backlog item starts local-only!
        let (inelig_task, _, _) = create_task_with_runner_and_clients(
            TaskRunArgs {
                workflow_id: "plan_implement_review".to_owned(),
                user_prompt: "Bypass check".to_owned(),
                target: root.clone(),
                input_file: None,
                jobs: 1,
                depends_on: Vec::new(),
                labels: vec!["chore".to_owned()],
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
        )
        .await
        .unwrap();
        *api.viewer_err.lock().unwrap() = Some("offline".to_owned());
        let updates_before = api.updated.lock().unwrap().len();
        let bypassed = start_task_with_runner_and_clients(
            &root,
            &TaskStartArgs {
                task_id: inelig_task.task_id,
                no_tracker: true,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(bypassed.status, TaskStatus::WaitingForUser);
        assert_eq!(api.updated.lock().unwrap().len(), updates_before);

        // 4. `forgra task run` creates & immediately claims before execution; `--no-tracker` skips.
        *api.viewer_err.lock().unwrap() = None;
        let created_before_run = api.created.lock().unwrap().len();
        let mut run_warnings = Vec::new();
        let (ran, _) = run_task_run_with_runner_and_clients(
            TaskRunArgs {
                workflow_id: "plan_implement_review".to_owned(),
                user_prompt: "Run from CLI".to_owned(),
                target: root.clone(),
                input_file: None,
                jobs: 1,
                depends_on: Vec::new(),
                labels: vec!["chore".to_owned()],
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut run_warnings,
        )
        .await
        .unwrap();
        assert!(run_warnings.is_empty(), "{run_warnings:?}");
        assert_eq!(ran.status, TaskStatus::WaitingForUser);
        assert_eq!(api.created.lock().unwrap().len(), created_before_run + 1);
        let ran_meta = ArtifactStore::open(&root, ran.task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert!(ran_meta.tracker_source.is_some());
        assert!(ran_meta.tracker_claim.is_some());

        let created_before_no_tracker_run = api.created.lock().unwrap().len();
        let (ran_local, _) = run_task_run_with_runner_and_clients(
            TaskRunArgs {
                workflow_id: "plan_implement_review".to_owned(),
                user_prompt: "Run local only".to_owned(),
                target: root.clone(),
                input_file: None,
                jobs: 1,
                depends_on: Vec::new(),
                labels: vec!["chore".to_owned()],
                no_tracker: true,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(ran_local.status, TaskStatus::WaitingForUser);
        assert_eq!(
            api.created.lock().unwrap().len(),
            created_before_no_tracker_run
        );

        // 5. Starting an unlinked local Backlog item (created while tracker was disabled, without
        //    --no-tracker) auto-creates and immediately claims when tracker is later enabled!
        let mut disabled_cfg = cfg.clone();
        disabled_cfg.trackers.get_mut("linear").unwrap().enabled = false;
        save_connector_config(&root, &disabled_cfg).unwrap();
        let created_before_unlinked = api.created.lock().unwrap().len();
        let (unlinked, _, _) = create_task_with_runner_and_clients(
            TaskRunArgs {
                workflow_id: "plan_implement_review".to_owned(),
                user_prompt: "Created while tracker disabled".to_owned(),
                target: root.clone(),
                input_file: None,
                jobs: 1,
                depends_on: Vec::new(),
                labels: vec!["chore".to_owned()],
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
        )
        .await
        .unwrap();
        assert_eq!(api.created.lock().unwrap().len(), created_before_unlinked);
        assert!(
            ArtifactStore::open(&root, unlinked.task_id)
                .unwrap()
                .read_metadata()
                .unwrap()
                .tracker_source
                .is_none()
        );
        // Re-enable tracker, then `forgra task start` auto-creates & immediately claims!
        save_connector_config(&root, &cfg).unwrap();
        let mut unlinked_warnings = Vec::new();
        let started_unlinked = start_task_with_runner_and_clients(
            &root,
            &TaskStartArgs {
                task_id: unlinked.task_id,
                no_tracker: false,
                json: false,
            },
            &make_runner(),
            &clients,
            &mut unlinked_warnings,
        )
        .await
        .unwrap();
        assert!(unlinked_warnings.is_empty(), "{unlinked_warnings:?}");
        assert_eq!(started_unlinked.status, TaskStatus::WaitingForUser);
        assert_eq!(
            api.created.lock().unwrap().len(),
            created_before_unlinked + 1
        );
        let unlinked_meta = ArtifactStore::open(&root, unlinked.task_id)
            .unwrap()
            .read_metadata()
            .unwrap();
        assert!(
            unlinked_meta
                .tracker_source
                .as_ref()
                .unwrap()
                .locally_created
        );
        assert!(unlinked_meta.tracker_claim.is_some());
    }

    #[tokio::test]
    async fn cli_plan_and_replan_accept_sync_tracker_and_report_redacted_warnings() {
        use crate::connectors::{
            ConnectorConfig, CreateLinearIssueRequest, LinearApi, LinearComment, LinearIssue,
            LinearIssueLabel, LinearTeam, LinearTeamWorkflowState, LinearUser, TrackerClaimClients,
            TrackerConnectorConfig, TrackerProvider, UpdateLinearIssueRequest,
            create_tracker_issue_for_local_task, save_connector_config,
        };
        use crate::harness_adapters::{FakeAction, FakeHarnessAdapter};
        use crate::test_support::temp_git_repo;
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct CliPlanSyncLinearApi {
            updated: Mutex<Vec<UpdateLinearIssueRequest>>,
            update_err: Mutex<Option<String>>,
        }

        impl LinearApi for CliPlanSyncLinearApi {
            fn viewer(&self) -> Result<LinearUser> {
                Ok(LinearUser {
                    id: "u-cli".to_owned(),
                    name: Some("CliUser".to_owned()),
                    email: None,
                })
            }
            fn get_issue(&self, issue_id: &str) -> Result<LinearIssue> {
                Ok(LinearIssue {
                    id: issue_id.to_owned(),
                    identifier: "ENG-55".to_owned(),
                    title: "Initial".to_owned(),
                    description: None,
                    url: Some("https://linear.app/acme/issue/ENG-55".to_owned()),
                    labels: Vec::new(),
                    state: None,
                    assignee: None,
                    team_id: Some("team-1".to_owned()),
                })
            }
            fn list_team_workflow_states(&self, _: &str) -> Result<Vec<LinearTeamWorkflowState>> {
                Ok(Vec::new())
            }
            fn update_issue(&self, req: &UpdateLinearIssueRequest) -> Result<LinearIssue> {
                if let Some(err) = self.update_err.lock().unwrap().clone() {
                    bail!("{err}");
                }
                self.updated.lock().unwrap().push(req.clone());
                self.get_issue(&req.issue_id)
            }
            fn team_by_key_or_id(&self, _: &str) -> Result<LinearTeam> {
                Ok(LinearTeam {
                    id: "team-1".to_owned(),
                    key: Some("ENG".to_owned()),
                })
            }
            fn list_open_issues(&self, _: &str) -> Result<Vec<LinearIssue>> {
                Ok(Vec::new())
            }
            fn list_issue_labels(&self, _: &str) -> Result<Vec<LinearIssueLabel>> {
                Ok(Vec::new())
            }
            fn create_issue(&self, req: &CreateLinearIssueRequest) -> Result<LinearIssue> {
                Ok(LinearIssue {
                    id: "lin-cli-55".to_owned(),
                    identifier: "ENG-55".to_owned(),
                    title: req.title.clone(),
                    description: Some(req.description.clone()),
                    url: Some("https://linear.app/acme/issue/ENG-55".to_owned()),
                    labels: Vec::new(),
                    state: None,
                    assignee: None,
                    team_id: Some("team-1".to_owned()),
                })
            }
            fn create_comment(&self, _: &str, _: &str) -> Result<LinearComment> {
                bail!("unused")
            }
            fn update_comment(&self, _: &str, _: &str) -> Result<Option<LinearComment>> {
                bail!("unused")
            }
        }

        let (_temp, root) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&root, false).unwrap();
        crate::harness_config::update_replan_minimum(
            &root,
            crate::harness_config::RefactorMinimum::Low,
        )
        .unwrap();
        let mut cfg = ConnectorConfig::default();
        cfg.trackers.insert(
            "linear".to_owned(),
            TrackerConnectorConfig {
                enabled: true,
                provider: TrackerProvider::Linear,
                sync_interval_minutes: 15,
                default_workflow_id: "plan_implement_review".to_owned(),
                auto_start_label: None,
                claim_on_start: false,
                create_for_local_tasks: true,
                backlog_statuses: Vec::new(),
                in_progress_status: None,
                backlog_label: None,
                in_progress_label: None,
                repo: None,
                team: Some("ENG".to_owned()),
                team_id: None,
                default_issue_create_labels: Vec::new(),
                default_create_labels: Vec::new(),
                site_url: None,
                project_key: None,
                sync_jql: None,
                issue_type: None,
                create_fields: Default::default(),
            },
        );
        save_connector_config(&root, &cfg).unwrap();

        let api = Arc::new(CliPlanSyncLinearApi::default());
        let clients = TrackerClaimClients::default().with_linear(api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "plan".into(),
                vec![FakeAction::text("# CLI Plan V1\n\nBody 1".into())],
            ),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(serde_json::json!({"labels": []}))],
            ),
            (
                "replan".into(),
                vec![FakeAction::text("# CLI Plan V2\n\nBody 2".into())],
            ),
        ]));
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(crate::workflows::types::HarnessKind::Codex, fake.clone());
        adapters.insert(crate::workflows::types::HarnessKind::Antigravity, fake);
        let runner = TaskRunner::new(built_in_registry().unwrap(), adapters)
            .with_tracker_clients(clients.clone());
        let prepared = runner
            .prepare_start_with_options(
                "plan_implement_review",
                WorkflowInput {
                    user_prompt: "CLI sync prompt".to_owned(),
                    target: root.clone(),
                    input: None,
                    image_attachments: Vec::new(),
                },
                1,
                TaskOptions::default().with_step_automation_overrides([
                    (
                        "plan".into(),
                        crate::workflows::types::StepAutomationMode::Manual,
                    ),
                    (
                        "replan".into(),
                        crate::workflows::types::StepAutomationMode::Manual,
                    ),
                ]),
            )
            .unwrap();
        create_tracker_issue_for_local_task(&root, prepared.task_id, &clients).unwrap();
        let waiting = runner
            .start_prepared(
                &root,
                prepared.task_id,
                crate::task_runner::TaskControl::default(),
            )
            .await
            .unwrap();
        assert_eq!(waiting.status, TaskStatus::WaitingForUser);
        // Unapproved manual plan must not have synced yet.
        assert!(api.updated.lock().unwrap().is_empty());

        // Approving plan via CLI triggers tracker sync.
        let (_saved, warnings) =
            accept_plan_approval_and_sync_with_clients(&root, prepared.task_id, "plan", &clients)
                .await
                .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        {
            let updates = api.updated.lock().unwrap();
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].title.as_deref(), Some("CLI Plan V1"));
            assert!(
                updates[0]
                    .description
                    .as_deref()
                    .unwrap()
                    .contains("## Plan\n\n# CLI Plan V1")
            );
        }

        // Resume runs replan and pauses for manual approval without syncing draft.
        let waiting_replan = runner.resume(&root, prepared.task_id).await.unwrap();
        assert_eq!(waiting_replan.status, TaskStatus::WaitingForUser);
        assert_eq!(api.updated.lock().unwrap().len(), 1);

        // Failure on replan approval sync returns redacted warning without failing approval.
        *api.update_err.lock().unwrap() =
            Some("Linear failed with lin_api_secret123456789012345678901234567890".to_owned());
        let (_saved_replan, replan_warnings) =
            accept_plan_approval_and_sync_with_clients(&root, prepared.task_id, "replan", &clients)
                .await
                .unwrap();
        assert_eq!(replan_warnings.len(), 1);
        assert!(!replan_warnings[0].contains("lin_api_secret123456789012345678901234567890"));
    }
}
