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
use crate::connectors::{JiraHostTrustCommandReport, trust_jira_host};
use crate::doctor::{DoctorOptions, format_report, run_doctor_with_options};
use crate::git::{
    GitRepo, PooledWorktreeSlotInventory, WorktreeInventory, WorktreePruneReport,
    WorktreeSlotStatus, discover_forgra_state_root,
};
use crate::github::{RestGitHubClient, create_issue_from_backlog_item, sync_issues};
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
    Trust {
        #[command(subcommand)]
        command: TrustCommand,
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
    Start(TaskIdJsonArgs),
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
enum TrustCommand {
    Codex(TrustProviderArgs),
    #[command(name = "antigravity", alias = "agy")]
    Antigravity(TrustProviderArgs),
    Opencode(TrustProviderArgs),
    Muse(TrustProviderArgs),
    Claude(TrustProviderArgs),
    Copilot(TrustProviderArgs),
    #[command(name = "jira-host")]
    JiraHost(TrustJiraHostArgs),
}

#[derive(Debug, Args)]
struct TrustProviderArgs {
    #[arg(value_name = "ACTION")]
    action: Option<String>,
    #[arg(value_name = "SCOPE")]
    scope: Option<String>,
    #[arg(long)]
    target: Option<Utf8PathBuf>,
    #[arg(long)]
    json: bool,
    #[arg(long = "workflow-full-access", hide = true)]
    legacy_workflow_full_access: bool,
    #[arg(long = "chat-full-access", hide = true)]
    legacy_chat_full_access: bool,
    #[arg(long = "revoke", hide = true)]
    legacy_revoke: bool,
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
        json: bool,
    ) -> Result<Self> {
        let labels = normalize_labels(labels.iter().map(String::as_str))?;

        Ok(Self {
            workflow_id: workflow_id.into(),
            input,
            jobs,
            options: TaskOptions::default()
                .with_depends_on(depends_on)
                .with_labels(labels),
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
            json,
        )
    }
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
struct TrustJiraHostArgs {
    #[arg(value_name = "SITE_URL")]
    site_url: String,
    #[arg(long)]
    target: Option<Utf8PathBuf>,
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
            let mut report = run_doctor_with_options(DoctorOptions {
                verbose_identity: args.verbose,
            });
            if let Some(entry) = report.harnesses.iter_mut().find(|h| h.name == "muse") {
                let detected = entry.clone();
                *entry = crate::muse::diagnose(detected).await;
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
        Some(Command::Trust { command }) => run_trust_command(command),
        Some(Command::Github { command }) => run_github_command(command),
        Some(Command::Automation { command }) => run_automation_command(command).await,
    }
}

async fn run_task_command(command: TaskCommand) -> Result<()> {
    match command {
        TaskCommand::Create(args) => create_task_command(args),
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
        TaskCommand::Start(args) => {
            let base = current_state_base()?;
            let runner = real_runner()?;
            let outcome = runner
                .start_prepared(
                    &base,
                    args.task_id,
                    crate::task_runner::TaskControl::default(),
                )
                .await?;
            print_outcome(args.json, &outcome)
        }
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

fn create_task_command(args: TaskRunArgs) -> Result<()> {
    let launch = PreparedLaunch::from_task_run_args(args)?;
    let runner = real_runner()?;
    let outcome = runner.create_pending_with_options(
        &launch.workflow_id,
        launch.input,
        launch.jobs,
        launch.options,
    )?;
    print_outcome(launch.json, &outcome)
}

async fn run_task_run_command(args: TaskRunArgs) -> Result<()> {
    let launch = PreparedLaunch::from_task_run_args(args)?;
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
    print_outcome(launch.json, &outcome)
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
                let client = RestGitHubClient::from_env()?;
                let link = create_issue_from_backlog_item(&base, args.backlog_id, &client)?;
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

fn run_task_pr_command(command: TaskPrCommand) -> Result<()> {
    let base = current_state_base()?;
    match command {
        TaskPrCommand::Create(args) => {
            let store = ArtifactStore::find_from(&base, args.task_id)?;
            let metadata = store.read_metadata()?;
            let code_host = crate::connectors::default_code_host(&base)?;
            let tracker_source = metadata.tracker_source();
            let branch = crate::connectors::tracker_branch_name_for_task(
                metadata.id,
                tracker_source.as_ref(),
                &metadata.title,
            );
            let item_id = enqueue_task_pr(
                &base,
                args.task_id,
                crate::artifacts::FINAL_PATCH_SELECTOR,
                Some(branch.clone()),
                code_host.and_then(|code_host| code_host.config.base_branch),
            )?;
            #[derive(Serialize)]
            struct PrCreateOutput {
                queue_item_id: Uuid,
                branch: String,
            }
            let output = PrCreateOutput {
                queue_item_id: item_id,
                branch,
            };
            print_value_or_text(args.json, &output, || {
                format!("queued task PR item {item_id} on branch {}", output.branch)
            })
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrustActionKind {
    Inspect,
    Grant,
    Revoke,
}

impl TrustActionKind {
    fn id(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Grant => "grant",
            Self::Revoke => "revoke",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TrustScopeStatus {
    pub(crate) scope: String,
    pub(crate) label: String,
    pub(crate) status: String,
    pub(crate) granted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct UnifiedTrustReport {
    pub(crate) provider: String,
    pub(crate) action: String,
    pub(crate) scope: Option<String>,
    pub(crate) target: String,
    pub(crate) repository: String,
    pub(crate) written: bool,
    pub(crate) warnings: Vec<String>,
    pub(crate) scopes: Vec<TrustScopeStatus>,
    pub(crate) details: Value,
}

fn trust_supported_scopes(provider: &str) -> &'static [&'static str] {
    match provider {
        "codex" | "antigravity" | "claude" => &[
            "repository",
            "workflow-full-access",
            "chat-full-access",
            "review-chat-full-access",
        ],
        "opencode" => &[
            "repository",
            "workflow-full-access",
            "chat-full-access",
            "ask-full-access",
            "review-chat-full-access",
        ],
        "muse" => &[
            "workspace",
            "workflow-full-access",
            "chat",
            "chat-full-access",
            "unsandboxed-shell",
        ],
        "copilot" => &["repository", "workflow-full-access", "chat-full-access"],
        _ => &[],
    }
}

fn parse_trust_args(
    provider: &str,
    args: &TrustProviderArgs,
) -> Result<(TrustActionKind, Option<String>)> {
    if args.legacy_workflow_full_access || args.legacy_chat_full_access || args.legacy_revoke {
        let legacy = if args.legacy_workflow_full_access {
            "--workflow-full-access outcome"
        } else if args.legacy_chat_full_access {
            "--chat-full-access outcome"
        } else {
            "--revoke outcome"
        };
        bail!(
            "legacy `forgra trust {provider} {legacy}` form was removed. Use `forgra trust {provider} grant <scope>` or `forgra trust {provider} revoke <scope>` \
             (supported scopes: {}). `forgra trust {provider}` now defaults to read-only inspect.",
            trust_supported_scopes(provider).join(", ")
        );
    }
    let action_raw = args
        .action
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("inspect")
        .to_ascii_lowercase();
    let action = match action_raw.as_str() {
        "inspect" => TrustActionKind::Inspect,
        "grant" => TrustActionKind::Grant,
        "revoke" => TrustActionKind::Revoke,
        other => {
            bail!("unsupported trust action '{other}' for {provider}; use inspect, grant or revoke")
        }
    };
    let scope = args
        .scope
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let supported = trust_supported_scopes(provider);
    if let Some(scope) = &scope {
        if scope == "all" {
            if action == TrustActionKind::Grant {
                bail!(
                    "`grant all` is not supported for {provider}; name each dangerous scope individually. Supported scopes: {}",
                    supported.join(", ")
                );
            }
        } else if !supported.contains(&scope.as_str()) {
            bail!(
                "unsupported trust scope '{scope}' for {provider}. Supported scopes: {}",
                supported.join(", ")
            );
        }
    } else if action != TrustActionKind::Inspect {
        bail!(
            "specify a {provider} trust scope for {action_raw}. Supported scopes: {}",
            supported.join(", ")
        );
    }
    Ok((action, scope))
}

fn trust_scope_status(id: &str, label: &str, granted: bool, inactive: bool) -> TrustScopeStatus {
    TrustScopeStatus {
        scope: id.to_owned(),
        label: label.to_owned(),
        granted,
        status: if granted {
            "granted".to_owned()
        } else if inactive {
            "inactive".to_owned()
        } else {
            "off".to_owned()
        },
    }
}

fn filter_trust_scopes(
    scopes: Vec<TrustScopeStatus>,
    action: TrustActionKind,
    requested: &Option<String>,
) -> Vec<TrustScopeStatus> {
    if action != TrustActionKind::Inspect {
        return scopes;
    }
    match requested.as_deref() {
        None | Some("all") => scopes,
        Some(want) => scopes.into_iter().filter(|s| s.scope == want).collect(),
    }
}

fn format_unified_trust_report(report: &UnifiedTrustReport) -> String {
    let mut out = format!(
        "{} trust for {}\naction: {}\n",
        report.provider, report.target, report.action
    );
    if let Some(scope) = &report.scope {
        let _ = writeln!(out, "scope: {scope}");
    }
    if report.scopes.is_empty() {
        out.push_str("  (no scopes)\n");
    } else {
        for scope in &report.scopes {
            let _ = writeln!(out, "  {}: {} ({})", scope.scope, scope.status, scope.label);
        }
    }
    let _ = writeln!(out, "written: {}", report.written);
    for warning in &report.warnings {
        let _ = writeln!(out, "warning: {warning}");
    }
    if let Some(path) = report
        .details
        .get("path")
        .or_else(|| report.details.get("trust_path"))
    {
        let _ = writeln!(out, "path: {path}");
    }
    out.trim_end().to_owned()
}

fn print_unified_trust(json: bool, report: &UnifiedTrustReport) -> Result<()> {
    print_value_or_text(json, report, || format_unified_trust_report(report))
}

fn run_trust_provider(provider: &str, args: TrustProviderArgs) -> Result<()> {
    let (action, scope) = parse_trust_args(provider, &args)?;
    let json = args.json;
    let report = match provider {
        "codex" => run_trust_codex(&args, action, &scope)?,
        "antigravity" => run_trust_antigravity(&args, action, &scope)?,
        "opencode" => run_trust_opencode(&args, action, &scope)?,
        "muse" => run_trust_muse(&args, action, &scope)?,
        "claude" => run_trust_claude(&args, action, &scope)?,
        "copilot" => run_trust_copilot(&args, action, &scope)?,
        other => bail!("unsupported trust provider '{other}'"),
    };
    print_unified_trust(json, &report)
}

fn run_trust_command(command: TrustCommand) -> Result<()> {
    match command {
        TrustCommand::Codex(args) => run_trust_provider("codex", args),
        TrustCommand::Antigravity(args) => run_trust_provider("antigravity", args),
        TrustCommand::Opencode(args) => run_trust_provider("opencode", args),
        TrustCommand::Muse(args) => run_trust_provider("muse", args),
        TrustCommand::Claude(args) => run_trust_provider("claude", args),
        TrustCommand::Copilot(args) => run_trust_provider("copilot", args),
        TrustCommand::JiraHost(args) => {
            let target = args.target.unwrap_or(current_utf8_dir()?);
            let repo = GitRepo::require(&target)?;
            let report = trust_jira_host(&repo.root, &args.site_url)?;
            print_value_or_text(args.json, &report, || {
                format_jira_host_trust_report(&report)
            })
        }
    }
}

fn trust_target_root(args: &TrustProviderArgs) -> Result<Utf8PathBuf> {
    let target = args.target.clone().unwrap_or(current_utf8_dir()?);
    Ok(GitRepo::require(&target)?.root)
}

fn trust_load_config(root: &Utf8Path) -> Result<crate::harness_config::ForgraConfig> {
    crate::runtime_config::load_validated_forgra_config(root)
        .with_context(|| format!("loading Forgra config from git root '{root}'"))
}

fn review_recomputable(
    root: &Utf8Path,
    config: &crate::harness_config::ForgraConfig,
    harness: crate::workflows::types::HarnessKind,
) -> Option<String> {
    crate::review_trust::ensure_review_full_access(config).ok()?;
    crate::review_trust::current_fingerprint(root, config, harness, None).ok()
}

fn run_trust_codex(
    args: &TrustProviderArgs,
    action: TrustActionKind,
    scope: &Option<String>,
) -> Result<UnifiedTrustReport> {
    use crate::codex_trust::{
        CodexTrustAction, CodexTrustScope, codex_trust_snapshot, revoke_codex_all,
        update_codex_scope,
    };
    use crate::workflows::types::HarnessKind;
    let root = trust_target_root(args)?;
    let config = trust_load_config(&root)?;
    let review_fp = review_recomputable(&root, &config, HarnessKind::Codex);
    let mut written = false;
    let mut warnings: Vec<String> = Vec::new();
    if action == TrustActionKind::Revoke && scope.as_deref() == Some("all") {
        // Validate shared Review trust before deleting the provider record.
        let _ = crate::review_trust::load(&root)?;
        let (removed_main, _) = revoke_codex_all(&root)?;
        let removed_review = crate::review_trust::revoke_all_for_provider(
            &root,
            HarnessKind::Codex,
            review_fp.as_deref(),
        )?;
        written = removed_main || removed_review;
    } else if let Some(want) = scope.as_deref().filter(|s| *s != "all") {
        match want {
            "repository" | "workflow-full-access" | "chat-full-access" => {
                let mapped = match want {
                    "repository" => CodexTrustScope::Repository,
                    "workflow-full-access" => CodexTrustScope::WorkflowFullAccess,
                    _ => CodexTrustScope::ChatFullAccess,
                };
                let act = match action {
                    TrustActionKind::Inspect => CodexTrustAction::Inspect,
                    TrustActionKind::Grant => CodexTrustAction::Grant,
                    TrustActionKind::Revoke => CodexTrustAction::Revoke,
                };
                let (_, _, w) = update_codex_scope(&root, &config, act, mapped)?;
                written = w;
            }
            "review-chat-full-access" => match action {
                TrustActionKind::Inspect => {}
                TrustActionKind::Grant => {
                    crate::review_trust::ensure_review_full_access(&config)?;
                    let fp = review_fp
                        .clone()
                        .context("cannot compute current Review scope")?;
                    // Validate both stores before writing so a corrupt record
                    // cannot leave a half-applied repository grant.
                    let _ = crate::review_trust::load(&root)?;
                    let (_, _, w1) = update_codex_scope(
                        &root,
                        &config,
                        CodexTrustAction::Grant,
                        CodexTrustScope::Repository,
                    )?;
                    let w2 = crate::review_trust::grant(&root, &fp, HarnessKind::Codex)?;
                    written = w1 || w2;
                }
                TrustActionKind::Revoke => {
                    written = crate::review_trust::revoke_provider(
                        &root,
                        HarnessKind::Codex,
                        review_fp.as_deref(),
                    )?;
                }
            },
            _ => unreachable!("validated scope"),
        }
    }
    let snapshot = codex_trust_snapshot(&root)?;
    let review_trusted =
        crate::review_trust::provider_trusted(&root, HarnessKind::Codex, review_fp.as_deref())?;
    let review_repo_revoked = crate::codex_trust::repository_explicitly_revoked(&root)?;
    let review_granted = review_trusted && !review_repo_revoked;
    let review_inactive = review_trusted && review_repo_revoked;
    let repo_on = snapshot.repository_trusted;
    let workflow_stored = !snapshot.trusted_profiles.is_empty();
    let workflow_active = workflow_stored && snapshot.workflow_full_access_active;
    let workflow_inactive = workflow_stored && !snapshot.workflow_full_access_active;
    let scopes = vec![
        trust_scope_status(
            "repository",
            "Repository trust for Codex Default-chat Full Access",
            repo_on,
            false,
        ),
        trust_scope_status(
            "workflow-full-access",
            "Dangerous Codex profiles for workflow steps",
            workflow_active,
            workflow_inactive,
        ),
        trust_scope_status(
            "chat-full-access",
            "Full Access in Default chat",
            repo_on && snapshot.chat_full_access,
            !repo_on && snapshot.chat_full_access,
        ),
        trust_scope_status(
            "review-chat-full-access",
            "Full Access in Review chat",
            review_granted,
            review_inactive,
        ),
    ];
    if action == TrustActionKind::Grant && written {
        warnings.push(
            "Codex dangerous profiles and Default-chat Full Access act outside the ordinary sandbox."
                .to_owned(),
        );
    }
    Ok(UnifiedTrustReport {
        provider: "codex".to_owned(),
        action: action.id().to_owned(),
        scope: scope.clone(),
        target: root.to_string(),
        repository: root.to_string(),
        written,
        warnings,
        scopes: filter_trust_scopes(scopes, action, scope),
        details: serde_json::json!({
            "path": snapshot.trust_path,
            "trust_path": snapshot.trust_path,
            "repository_trusted": snapshot.repository_trusted,
            "repository": snapshot.repository_trusted,
            "chat_full_access": snapshot.chat_full_access,
            "trusted_profiles": snapshot.trusted_profiles,
            "workflow_full_access": snapshot.trusted_profiles,
            "workflow_full_access_active": snapshot.workflow_full_access_active,
            "review_chat_full_access": review_granted,
            "review_path": crate::review_trust::review_path(&root)?,
        }),
    })
}

fn run_trust_antigravity(
    args: &TrustProviderArgs,
    action: TrustActionKind,
    scope: &Option<String>,
) -> Result<UnifiedTrustReport> {
    use crate::antigravity_trust::{Action, Scope};
    let root = trust_target_root(args)?;

    let written = if action == TrustActionKind::Revoke && scope.as_deref() == Some("all") {
        // Validate shared Review trust before deleting the provider record.
        let _ = crate::review_trust::load(&root)?;
        let (removed, _) = crate::antigravity_trust::revoke_all(&root)?;
        let review_fp = trust_load_config(&root).ok().and_then(|config| {
            review_recomputable(
                &root,
                &config,
                crate::workflows::types::HarnessKind::Antigravity,
            )
        });
        let removed_review = crate::review_trust::revoke_all_for_provider(
            &root,
            crate::workflows::types::HarnessKind::Antigravity,
            review_fp.as_deref(),
        )?;
        removed || removed_review
    } else {
        let act = match action {
            TrustActionKind::Inspect => Action::Inspect,
            TrustActionKind::Grant => Action::Grant,
            TrustActionKind::Revoke => Action::Revoke,
        };
        let mapped = match scope.as_deref() {
            None | Some("all") => None,
            Some("repository") => Some(Scope::Repository),
            Some("workflow-full-access") => Some(Scope::WorkflowFullAccess),
            Some("chat-full-access") => Some(Scope::ChatFullAccess),
            Some(_) => Some(Scope::ReviewChatFullAccess),
        };
        let (_, w, _) = crate::antigravity_trust::update(&root, act, mapped)?;
        w
    };
    let (grants, _, path) =
        crate::antigravity_trust::update(&root, crate::antigravity_trust::Action::Inspect, None)?;
    let repo_on = grants.enabled(Scope::Repository);
    let scopes = Scope::ALL
        .iter()
        .map(|s| {
            let stored = grants.enabled(*s);
            let granted = stored && (repo_on || *s == Scope::Repository);
            let inactive = stored && !repo_on && *s != Scope::Repository;
            trust_scope_status(s.id(), s.label(), granted, inactive)
        })
        .collect();
    Ok(UnifiedTrustReport {
        provider: "antigravity".to_owned(),
        action: action.id().to_owned(),
        scope: scope.clone(),
        target: root.to_string(),
        repository: root.to_string(),
        written,
        warnings: vec![crate::antigravity_trust::WARNING.to_owned()],
        scopes: filter_trust_scopes(scopes, action, scope),
        details: serde_json::json!({
            "path": path,
            "trust_path": path,
            "repository": grants.enabled(Scope::Repository),
            "repository_trusted": grants.enabled(Scope::Repository),
            "workflow_full_access": grants.workflow_profiles(),
            "chat_full_access": grants.enabled(Scope::ChatFullAccess),
            "review_chat_full_access": grants.enabled(Scope::ReviewChatFullAccess),
            "warning": crate::antigravity_trust::WARNING,
        }),
    })
}

fn run_trust_opencode(
    args: &TrustProviderArgs,
    action: TrustActionKind,
    scope: &Option<String>,
) -> Result<UnifiedTrustReport> {
    use crate::workflows::types::HarnessKind;
    let root = trust_target_root(args)?;
    let config = trust_load_config(&root)?;
    let review_fp = review_recomputable(&root, &config, HarnessKind::OpenCode);
    let mut written = false;
    use crate::opencode_trust as oc;
    oc::validate_trust_record(&root)?;
    if action == TrustActionKind::Revoke && scope.as_deref() == Some("all") {
        // Validate shared Review, chat and Ask records before deleting any store.
        let _ = crate::review_trust::load(&root)?;
        let _ = oc::chat::stored_agents(&root)?;
        oc::ask::validate_existing(&root)?;
        let (main, _) = oc::revoke_opencode_all(&root)?;
        let (chat, _) = oc::chat::revoke_all_chat_agents(&root)?;
        let ask_removed = oc::ask::remove_existing(&root)?;
        let review = crate::review_trust::revoke_all_for_provider(
            &root,
            HarnessKind::OpenCode,
            review_fp.as_deref(),
        )?;
        written = main || chat || ask_removed || review;
    } else if let Some(want) = scope.as_deref().filter(|s| *s != "all") {
        match (action, want) {
            (TrustActionKind::Inspect, _) => {}
            (_, "repository") => {
                written = if action == TrustActionKind::Grant {
                    oc::trust_opencode_repository_only(&root)?.written
                } else {
                    oc::revoke_opencode_repository(&root)?
                };
            }
            (_, "workflow-full-access") => {
                written = if action == TrustActionKind::Grant {
                    oc::trust_opencode_workflow_full_access(&root, &config)?.written
                } else {
                    oc::revoke_opencode_workflow(&root)?
                };
            }
            (_, "chat-full-access") => {
                let (_, before_ok) = oc::chat::configured_agent_authorized(&root, &config)?;
                let repo_before = oc::launch_trust_for_repo(&root).repository;
                written = if action == TrustActionKind::Grant {
                    oc::chat::grant_configured_agent_full_access(&root, &config)?;
                    let (_, after_ok) = oc::chat::configured_agent_authorized(&root, &config)?;
                    let repo_after = oc::launch_trust_for_repo(&root).repository;
                    !before_ok || !repo_before || (!after_ok && repo_after)
                } else {
                    oc::chat::revoke_configured_agent_full_access(&root, &config)?
                };
            }
            (_, "ask-full-access") => {
                let before = ask_trusted(&root);
                let repo_before = oc::launch_trust_for_repo(&root).repository;
                if action == TrustActionKind::Grant {
                    oc::ask::Scope::load(&root)?.set(true)?;
                    oc::trust_opencode_repository_only(&root)?;
                    let after = ask_trusted(&root);
                    let repo_after = oc::launch_trust_for_repo(&root).repository;
                    written = before != after || repo_before != repo_after;
                } else {
                    oc::ask::revoke_existing(&root)?;
                    written = before;
                }
            }
            (_, "review-chat-full-access") => match action {
                TrustActionKind::Grant => {
                    crate::review_trust::ensure_review_full_access(&config)?;
                    let fp = review_fp
                        .clone()
                        .context("cannot compute current Review scope")?;
                    // Validate shared Review trust before writing repository trust.
                    let _ = crate::review_trust::load(&root)?;
                    let repo_written = oc::trust_opencode_repository_only(&root)?.written;
                    let review_written =
                        crate::review_trust::grant(&root, &fp, HarnessKind::OpenCode)?;
                    written = repo_written || review_written;
                }
                TrustActionKind::Revoke => {
                    written = crate::review_trust::revoke_provider(
                        &root,
                        HarnessKind::OpenCode,
                        review_fp.as_deref(),
                    )?;
                }
                TrustActionKind::Inspect => {}
            },
            _ => unreachable!("validated scope"),
        }
    }
    let evaluation = oc::evaluate_opencode_trust(&root, &config)?;
    let launch = oc::launch_trust_for_repo(&root);
    let agents = oc::chat::stored_agents(&root)?;
    let (configured_agent, configured_authorized) =
        oc::chat::configured_agent_authorized(&root, &config)?;
    let ask_ok = ask_trusted(&root);
    let review_ok =
        crate::review_trust::provider_trusted(&root, HarnessKind::OpenCode, review_fp.as_deref())?;
    let repo_on = evaluation.repository_trusted;
    let review_granted = repo_on && review_ok;
    let review_inactive = review_ok && !repo_on;
    let full_access_profiles = oc::stored_full_access_profiles(&root)?;
    let workflow_stored = !full_access_profiles.is_empty();
    let scopes = vec![
        trust_scope_status(
            "repository",
            "Repository trust for OpenCode project configuration and writable runs",
            repo_on,
            false,
        ),
        trust_scope_status(
            "workflow-full-access",
            "Full Access for mapped workflow profiles",
            repo_on
                && launch.full_access
                && workflow_stored
                && !evaluation.has_untrusted_full_access(),
            workflow_stored && (!repo_on || !launch.full_access),
        ),
        trust_scope_status(
            "chat-full-access",
            "Full Access for the configured Default-chat agent",
            configured_authorized,
            !agents.is_empty() && !repo_on,
        ),
        trust_scope_status(
            "ask-full-access",
            "Full Access consent for ordinary Ask",
            ask_ok,
            false,
        ),
        trust_scope_status(
            "review-chat-full-access",
            "Full Access in Review chat",
            review_granted,
            review_inactive,
        ),
    ];
    Ok(UnifiedTrustReport {
        provider: "opencode".to_owned(),
        action: action.id().to_owned(),
        scope: scope.clone(),
        target: root.to_string(),
        repository: root.to_string(),
        written,
        warnings: evaluation.warnings.clone(),
        scopes: filter_trust_scopes(scopes, action, scope),
        details: serde_json::json!({
            "path": evaluation.trust_path,
            "trust_path": evaluation.trust_path,
            "repository_trusted": repo_on,
            "repository": repo_on,
            "full_access": launch.full_access,
            "full_access_profiles": full_access_profiles,
            "untrusted_full_access_profiles": evaluation.untrusted_full_access_profiles,
            "chat_agents": agents,
            "stored_agents": agents,
            "configured_agent": configured_agent,
            "configured_agent_authorized": configured_authorized,
            "ask_full_access": ask_ok,
            "review_chat_full_access": review_granted,
            "review_path": crate::review_trust::review_path(&root)?,
        }),
    })
}

fn ask_trusted(root: &Utf8Path) -> bool {
    crate::opencode_trust::ask::Scope::load(root)
        .and_then(|s| s.trusted(false))
        .unwrap_or(false)
}

fn run_trust_muse(
    args: &TrustProviderArgs,
    action: TrustActionKind,
    scope: &Option<String>,
) -> Result<UnifiedTrustReport> {
    use crate::muse_trust::{Action, Scope};
    let target = args.target.clone().unwrap_or(current_utf8_dir()?);
    let root = GitRepo::verified_state_root(&target)?;
    let written;
    let grants;
    if action == TrustActionKind::Revoke && scope.as_deref() == Some("all") {
        let existed =
            crate::trust_store::trust_path(&root, crate::workflows::types::HarnessKind::Muse)?
                .try_exists()?;
        let (g, _) = crate::muse_trust::revoke_all(&root)?;
        grants = g;
        written = existed;
    } else {
        let act = match action {
            TrustActionKind::Inspect => Action::Inspect,
            TrustActionKind::Grant => Action::Grant,
            TrustActionKind::Revoke => Action::Revoke,
        };
        let mapped = match scope.as_deref().filter(|s| *s != "all") {
            None => None,
            Some("workspace") => Some(Scope::Workspace),
            Some("workflow-full-access") => Some(Scope::WorkflowFullAccess),
            Some("chat") => Some(Scope::Chat),
            Some("chat-full-access") => Some(Scope::ChatFullAccess),
            Some(_) => Some(Scope::UnsandboxedShell),
        };
        let before = crate::muse_trust::update(&root, Action::Inspect, None).ok();
        grants = crate::muse_trust::update(&root, act, mapped)?;
        written = action != TrustActionKind::Inspect
            && before.as_ref().map(|b| serde_json::to_value(b).ok())
                != Some(serde_json::to_value(&grants).ok());
    }
    let scopes: Vec<TrustScopeStatus> = Scope::ALL
        .iter()
        .map(|s| trust_scope_status(s.command(), s.label(), grants.enabled(*s), false))
        .collect();
    let unsandboxed_on = grants.enabled(Scope::UnsandboxedShell);
    let trust_path =
        crate::trust_store::trust_path(&root, crate::workflows::types::HarnessKind::Muse)?;
    let mut details = serde_json::to_value(&grants)?;
    if let Some(details) = details.as_object_mut() {
        details.insert("path".into(), serde_json::json!(trust_path));
        details.insert("trust_path".into(), serde_json::json!(trust_path));
    }
    Ok(UnifiedTrustReport {
        provider: "muse".to_owned(),
        action: action.id().to_owned(),
        scope: scope.clone(),
        target: root.to_string(),
        repository: root.to_string(),
        written,
        warnings: if unsandboxed_on
            || (action == TrustActionKind::Grant && scope.as_deref() == Some("unsandboxed-shell"))
        {
            vec![crate::muse_trust::SHELL_WARNING.to_owned()]
        } else {
            Vec::new()
        },
        scopes: filter_trust_scopes(scopes, action, scope),
        details,
    })
}

fn run_trust_claude(
    args: &TrustProviderArgs,
    action: TrustActionKind,
    scope: &Option<String>,
) -> Result<UnifiedTrustReport> {
    use crate::claude_trust::{Action, Scope};
    let target = args.target.clone().unwrap_or(current_utf8_dir()?);
    let root = GitRepo::require(&target)?.root;

    let grants;
    let written = if action == TrustActionKind::Revoke && scope.as_deref() == Some("all") {
        // Validate shared Review trust before deleting the provider record.
        let _ = crate::review_trust::load(&root)?;
        let existed =
            crate::trust_store::trust_path(&root, crate::workflows::types::HarnessKind::Claude)?
                .try_exists()?;
        let (g, _) = crate::claude_trust::revoke_all(&root)?;
        grants = g;
        let review_fp = trust_load_config(&root).ok().and_then(|config| {
            review_recomputable(&root, &config, crate::workflows::types::HarnessKind::Claude)
        });
        let removed_review = crate::review_trust::revoke_all_for_provider(
            &root,
            crate::workflows::types::HarnessKind::Claude,
            review_fp.as_deref(),
        )?;
        existed || removed_review
    } else {
        let act = match action {
            TrustActionKind::Inspect => Action::Inspect,
            TrustActionKind::Grant => Action::Grant,
            TrustActionKind::Revoke => Action::Revoke,
        };
        let mapped = match scope.as_deref().filter(|s| *s != "all") {
            None => None,
            Some("repository") => Some(Scope::Repository),
            Some("workflow-full-access") => Some(Scope::WorkflowFullAccess),
            Some("chat-full-access") => Some(Scope::ChatFullAccess),
            Some(_) => Some(Scope::ReviewChatFullAccess),
        };
        let before = crate::claude_trust::update(&root, Action::Inspect, None).ok();
        grants = crate::claude_trust::update(&root, act, mapped)?;
        action != TrustActionKind::Inspect
            && before.as_ref().map(|b| serde_json::to_value(b).ok())
                != Some(serde_json::to_value(&grants).ok())
    };
    let repo_on = grants.repository;
    let scopes: Vec<TrustScopeStatus> = Scope::ALL
        .iter()
        .map(|s| {
            let stored = grants.enabled(*s);
            let granted = stored && (repo_on || *s == Scope::Repository);
            let inactive = stored && !repo_on && *s != Scope::Repository;
            trust_scope_status(s.id(), s.label(), granted, inactive)
        })
        .collect();
    let trust_path =
        crate::trust_store::trust_path(&root, crate::workflows::types::HarnessKind::Claude)?;
    let mut details = serde_json::to_value(&grants)?;
    if let Some(details) = details.as_object_mut() {
        details.insert("path".into(), serde_json::json!(trust_path));
        details.insert("trust_path".into(), serde_json::json!(trust_path));
    }
    Ok(UnifiedTrustReport {
        provider: "claude".to_owned(),
        action: action.id().to_owned(),
        scope: scope.clone(),
        target: root.to_string(),
        repository: root.to_string(),
        written,
        warnings: Vec::new(),
        scopes: filter_trust_scopes(scopes, action, scope),
        details,
    })
}

fn run_trust_copilot(
    args: &TrustProviderArgs,
    action: TrustActionKind,
    scope: &Option<String>,
) -> Result<UnifiedTrustReport> {
    use crate::copilot_trust::{Action, Scope};
    let target = args.target.clone().unwrap_or(current_utf8_dir()?);
    let root = GitRepo::verified_state_root(&target)?;

    let (details, written) = if action == TrustActionKind::Revoke && scope.as_deref() == Some("all")
    {
        let (value, w) = crate::copilot_trust::revoke_all(&root)?;
        (value, w)
    } else {
        let act = match action {
            TrustActionKind::Inspect => Action::Inspect,
            TrustActionKind::Grant => Action::Grant,
            TrustActionKind::Revoke => Action::Revoke,
        };
        let mapped = match scope.as_deref().filter(|s| *s != "all") {
            None => Scope::Repository,
            Some("repository") => Scope::Repository,
            Some("workflow-full-access") => Scope::WorkflowFullAccess,
            Some(_) => Scope::ChatFullAccess,
        };
        let (value, w) = crate::copilot_trust::update_scoped(&root, act, mapped)?;
        (value, w && action != TrustActionKind::Inspect)
    };
    let snapshot = crate::copilot_trust::snapshot(&root);
    let repo_on = snapshot
        .as_ref()
        .is_some_and(|g| g.enabled(Scope::Repository));
    let scopes: Vec<TrustScopeStatus> = Scope::ALL
        .iter()
        .map(|s| {
            let stored = snapshot.as_ref().is_some_and(|g| match s {
                Scope::Repository => g.enabled(Scope::Repository),
                Scope::WorkflowFullAccess => !g.workflow_profiles().is_empty(),
                Scope::ChatFullAccess => g.chat_stored(),
            });
            let granted = stored && (repo_on || *s == Scope::Repository);
            let inactive = stored && !repo_on && *s != Scope::Repository;
            trust_scope_status(s.id(), s.label(), granted, inactive)
        })
        .collect();
    Ok(UnifiedTrustReport {
        provider: "copilot".to_owned(),
        action: action.id().to_owned(),
        scope: scope.clone(),
        target: root.to_string(),
        repository: root.to_string(),
        written,
        warnings: vec![crate::copilot_trust::WARNING.to_owned()],
        scopes: filter_trust_scopes(scopes, action, scope),
        details,
    })
}

/// Shared trust dispatch for the Settings Trust overlay. Inspect is
/// read-only; grant/revoke run only from explicit overlay actions in the
/// owning TUI.
pub(crate) fn trust_overlay_report(
    harness: crate::workflows::types::HarnessKind,
    target: &Utf8Path,
    action: TrustActionKind,
    scope: Option<&str>,
) -> Result<UnifiedTrustReport> {
    let args = TrustProviderArgs {
        action: None,
        scope: None,
        target: Some(target.to_owned()),
        json: false,
        legacy_workflow_full_access: false,
        legacy_chat_full_access: false,
        legacy_revoke: false,
    };
    let scope = scope.map(str::to_owned);
    use crate::workflows::types::HarnessKind::*;
    match harness.real_kind() {
        Codex => run_trust_codex(&args, action, &scope),
        Antigravity => run_trust_antigravity(&args, action, &scope),
        OpenCode => run_trust_opencode(&args, action, &scope),
        Muse => run_trust_muse(&args, action, &scope),
        Claude => run_trust_claude(&args, action, &scope),
        Copilot => run_trust_copilot(&args, action, &scope),
        FakeCodex | FakeAntigravity | FakeOpenCode | FakeMuse | FakeCopilot => {
            unreachable!("real_kind normalizes fake harness variants")
        }
    }
}

/// Scopes whose grant requires explicit confirmation in trust surfaces.
pub(crate) fn trust_scope_dangerous(scope: &str) -> bool {
    matches!(
        scope,
        "workflow-full-access"
            | "chat-full-access"
            | "review-chat-full-access"
            | "ask-full-access"
            | "unsandboxed-shell"
    )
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

fn format_jira_host_trust_report(report: &JiraHostTrustCommandReport) -> String {
    if report.built_in_trusted {
        return format!(
            "Jira host {} is built-in trusted\npath: {}",
            report.normalized_origin, report.trust_path
        );
    }
    if report.written {
        format!(
            "trusted Jira host {}\npath: {}",
            report.normalized_origin, report.trust_path
        )
    } else {
        format!(
            "Jira host {} already trusted\npath: {}",
            report.normalized_origin, report.trust_path
        )
    }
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
    format!(
        "automation evaluated: launched {}, skipped {}, errors {}; {}",
        report.launched,
        report.skipped.len(),
        report.errors.len(),
        queue
    )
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
        let saved = accept_plan_approval(cwd, args.task_id, &args.step_id)?;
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

    use crate::artifacts::TaskKind;
    use crate::queue::{
        QueueCommitMessage, QueueItemKind, QueueItemSource, QueueItemStatus, QueuePhase,
        QueueStore, QueueTaskDeliveryDestination,
    };
    use crate::test_support::{temp_git_repo, temp_utf8_dir};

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
    fn trust_codex_command_parses_target_and_json() {
        let cli = Cli::parse_from(["forgra", "trust", "codex", "--target", ".", "--json"]);
        match cli.command {
            Some(Command::Trust {
                command: TrustCommand::Codex(args),
            }) => {
                assert_eq!(args.target.as_deref(), Some(Utf8Path::new(".")));
                assert!(args.json);
                assert_eq!(args.action, None);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        // Bare provider defaults to inspect; agy alias parses as antigravity.
        let cli = Cli::parse_from(["forgra", "trust", "agy", "grant", "repository"]);
        assert!(matches!(
            cli.command,
            Some(Command::Trust {
                command: TrustCommand::Antigravity(_)
            })
        ));
    }

    #[test]
    fn trust_args_validation_enforces_scopes_and_clean_break() {
        let mk = |parts: &[&str]| {
            let mut argv = vec!["forgra", "trust"];
            argv.extend_from_slice(parts);
            let cli = Cli::parse_from(argv);
            match cli.command {
                Some(Command::Trust {
                    command: TrustCommand::Codex(args),
                }) => args,
                _ => panic!("not codex trust"),
            }
        };
        // grant without scope fails with supported list
        let err = parse_trust_args("codex", &mk(&["codex", "grant"])).unwrap_err();
        assert!(err.to_string().contains("workflow-full-access"), "{err}");
        // grant all rejected
        let err = parse_trust_args("codex", &mk(&["codex", "grant", "all"])).unwrap_err();
        assert!(err.to_string().contains("grant all"), "{err}");
        // unsupported scope lists supported ones
        let err =
            parse_trust_args("copilot", &mk(&["codex", "grant", "ask-full-access"])).unwrap_err();
        assert!(err.to_string().contains("unsupported trust scope"), "{err}");
        // legacy copilot flag rejected naming grant replacement
        let err =
            parse_trust_args("copilot", &mk(&["codex", "--workflow-full-access"])).unwrap_err();
        assert!(err.to_string().contains("grant <scope>"), "{err}");
        // revoke all and bare inspect are fine
        assert!(parse_trust_args("codex", &mk(&["codex", "revoke", "all"])).is_ok());
        assert!(parse_trust_args("codex", &mk(&["codex"])).is_ok());
        assert!(parse_trust_args("codex", &mk(&["codex", "inspect", "repository"])).is_ok());
    }

    #[test]
    fn unified_trust_report_text_includes_scopes_and_written_state() {
        let report = UnifiedTrustReport {
            provider: "codex".into(),
            action: "grant".into(),
            scope: Some("repository".into()),
            target: "/repo".into(),
            repository: "/repo".into(),
            written: true,
            warnings: vec!["careful".into()],
            scopes: vec![TrustScopeStatus {
                scope: "repository".into(),
                label: "Repository".into(),
                status: "granted".into(),
                granted: true,
            }],
            details: serde_json::json!({ "path": "/repo/.git/info/forgra-codex-trust.json" }),
        };
        let text = format_unified_trust_report(&report);
        assert!(text.contains("codex"), "{text}");
        assert!(text.contains("repository: granted (Repository)"), "{text}");
        assert!(text.contains("written: true"), "{text}");
        assert!(text.contains("warning: careful"), "{text}");
    }

    #[test]
    fn trust_jira_host_command_parses_site_url_target_and_json() {
        let cli = Cli::parse_from([
            "forgra",
            "trust",
            "jira-host",
            "https://jira.example.test/base",
            "--target",
            ".",
            "--json",
        ]);
        match cli.command {
            Some(Command::Trust {
                command: TrustCommand::JiraHost(args),
            }) => {
                assert_eq!(args.site_url, "https://jira.example.test/base");
                assert_eq!(args.target.as_deref(), Some(Utf8Path::new(".")));
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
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
}
