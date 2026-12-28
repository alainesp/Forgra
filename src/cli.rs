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
use crate::codex_trust::{CodexTrustCommandReport, trust_codex_config};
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
use crate::opencode_trust::{OpenCodeTrustCommandReport, trust_opencode_config};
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
    Codex(TrustCodexArgs),
    Opencode(TrustOpencodeArgs),
    /// Inspect, grant or revoke Claude Code repository and Full Access permissions.
    Claude {
        #[arg(value_enum, default_value = "inspect")]
        action: crate::claude_trust::Action,
        #[arg(value_enum)]
        scope: Option<crate::claude_trust::Scope>,
        #[arg(long)]
        target: Option<Utf8PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Trust Copilot project configuration. Shell commands may run unsandboxed.
    Copilot {
        #[arg(long)]
        target: Option<Utf8PathBuf>,
        #[arg(long)]
        workflow_full_access: bool,
        #[arg(long)]
        chat_full_access: bool,
        /// Revoke selected Full Access grants, or all Copilot trust if no scope is given.
        #[arg(long)]
        revoke: bool,
        #[arg(long)]
        json: bool,
    },
    /// Workspace trust enables project instructions, skills and integrations.
    Muse {
        #[arg(value_enum, default_value = "inspect")]
        action: crate::muse_trust::Action,
        #[arg(value_enum)]
        scope: Option<crate::muse_trust::Scope>,
        #[arg(long)]
        target: Option<Utf8PathBuf>,
        #[arg(long)]
        json: bool,
    },
    #[command(name = "jira-host")]
    JiraHost(TrustJiraHostArgs),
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
struct TrustCodexArgs {
    #[arg(long)]
    target: Option<Utf8PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct TrustOpencodeArgs {
    #[arg(long)]
    target: Option<Utf8PathBuf>,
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

fn run_trust_command(command: TrustCommand) -> Result<()> {
    match command {
        TrustCommand::Claude {
            target,
            action,
            scope,
            json,
        } => {
            let target = target.unwrap_or(current_utf8_dir()?);
            let report = crate::claude_trust::update(&target, action, scope)?;
            let text = serde_json::to_string_pretty(&report)?;
            print_value_or_text(json, &report, || text)
        }
        TrustCommand::Copilot {
            target,
            workflow_full_access,
            chat_full_access,
            revoke,
            json,
        } => {
            if !revoke {
                eprintln!("{}", crate::copilot_trust::WARNING);
            }
            let report = crate::copilot_trust::update(
                &target.unwrap_or(current_utf8_dir()?),
                workflow_full_access,
                chat_full_access,
                revoke,
            )?;
            let text = serde_json::to_string_pretty(&report)?;
            print_value_or_text(json, &report, || text)
        }
        TrustCommand::Muse {
            target,
            action,
            scope,
            json,
        } => {
            let target = target.unwrap_or(current_utf8_dir()?);
            let report = crate::muse_trust::update(&target, action, scope)?;
            let text = serde_json::to_string_pretty(&report)?;
            print_value_or_text(json, &report, || text)
        }
        TrustCommand::Codex(args) => {
            let target = args.target.unwrap_or(current_utf8_dir()?);
            let repo = GitRepo::require(&target)?;
            let config = crate::runtime_config::load_validated_forgra_config(&repo.root)
                .with_context(|| format!("loading Forgra config from git root '{}'", repo.root))?;
            let report = trust_codex_config(&repo.root, &config)?;
            print_value_or_text(args.json, &report, || format_codex_trust_report(&report))
        }
        TrustCommand::Opencode(args) => {
            let target = args.target.unwrap_or(current_utf8_dir()?);
            let repo = GitRepo::require(&target)?;
            let config = crate::runtime_config::load_validated_forgra_config(&repo.root)
                .with_context(|| format!("loading Forgra config from git root '{}'", repo.root))?;
            let report = trust_opencode_config(&repo.root, &config)?;
            print_value_or_text(args.json, &report, || format_opencode_trust_report(&report))
        }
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

fn format_codex_trust_report(report: &CodexTrustCommandReport) -> String {
    if report.trusted_profiles.is_empty() {
        return "no dangerous Codex repo config entries found".to_owned();
    }
    let profiles = report.trusted_profiles.join(", ");
    if report.written {
        format!(
            "trusted dangerous Codex profiles: {profiles}\npath: {}",
            report.trust_path
        )
    } else {
        format!(
            "dangerous Codex profiles already trusted: {profiles}\npath: {}",
            report.trust_path
        )
    }
}

fn format_opencode_trust_report(report: &OpenCodeTrustCommandReport) -> String {
    let status = if report.written {
        "trusted repository OpenCode configuration"
    } else if report.repository_trusted {
        "repository OpenCode configuration already trusted"
    } else {
        "OpenCode trust was not written"
    };
    let mut text = status.to_owned();
    if !report.full_access_profiles.is_empty() {
        text.push_str(&format!(
            "\nFull Access profiles acknowledged: {}",
            report.full_access_profiles.join(", ")
        ));
    }
    for entry in &report.dangerous_entries {
        text.push_str(&format!("\nwarning: {entry}"));
    }
    text.push_str(&format!("\npath: {}", report.trust_path));
    text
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
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn codex_trust_report_text_is_profile_oriented() {
        let trust_path = Utf8PathBuf::from(".git/info/forgra-codex-trust.json");
        let report = CodexTrustCommandReport {
            trust_path: trust_path.clone(),
            trusted_profiles: vec!["alpha".to_owned(), "beta".to_owned()],
            written: true,
            dangerous_entries: Vec::new(),
        };
        assert_eq!(
            format_codex_trust_report(&report),
            "trusted dangerous Codex profiles: alpha, beta\npath: .git/info/forgra-codex-trust.json"
        );

        let unchanged = CodexTrustCommandReport {
            written: false,
            ..report
        };
        assert_eq!(
            format_codex_trust_report(&unchanged),
            "dangerous Codex profiles already trusted: alpha, beta\npath: .git/info/forgra-codex-trust.json"
        );

        let safe = CodexTrustCommandReport {
            trust_path,
            trusted_profiles: Vec::new(),
            written: false,
            dangerous_entries: Vec::new(),
        };
        assert_eq!(
            format_codex_trust_report(&safe),
            "no dangerous Codex repo config entries found"
        );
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
