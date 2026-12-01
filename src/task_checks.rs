use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, StepStatus, TaskKind, TaskMetadata, TaskStatus, reset_rework_descendants,
    task_metadata_path, tasks_root,
};
use crate::bounded_process::{
    BoundedProcessTimeout, ProcessOptions, ProcessTermination, run_async_command,
};
use crate::git::GitRepo;
use crate::harness_config::{load_forgra_config, load_validated_forgra_config};
use crate::launch_manifest::{resume_tui_launch_manifest, write_tui_launch_manifest};
use crate::log_redaction::{redact_command_args, redact_secrets};
use crate::project_environment::ProjectCommandEnvironment;
use crate::task_options::restore_task_options;
use crate::tui::tui_workspace_lock_is_held;
use crate::workflows::types::{
    CheckCommandResult, RunChecksResult, Step, StepKind, ToolSpec, WorkflowGraph,
};

const HISTORY_KIND: &str = "task_checks_migration";
pub(crate) const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone)]
pub(crate) enum CheckCommandProgress {
    Started {
        index: usize,
        command: Vec<String>,
    },
    Finished {
        index: usize,
        result: CheckCommandResult,
    },
    Errored {
        index: usize,
        command: Vec<String>,
        error: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckFailurePolicy {
    PropagateError,
    RecordFailedCommand,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CheckRunOptions<'a> {
    pub label_prefix: &'a str,
    pub timeout: Duration,
    pub fail_fast: bool,
    pub git_non_interactive: bool,
    pub failure_policy: CheckFailurePolicy,
}

impl CheckRunOptions<'static> {
    pub(crate) fn workflow(timeout: Duration) -> Self {
        Self {
            label_prefix: "workflow",
            timeout,
            fail_fast: false,
            git_non_interactive: false,
            failure_policy: CheckFailurePolicy::PropagateError,
        }
    }

    pub(crate) fn queue(timeout: Duration) -> Self {
        Self {
            label_prefix: "queue",
            timeout,
            fail_fast: true,
            git_non_interactive: true,
            failure_policy: CheckFailurePolicy::RecordFailedCommand,
        }
    }
}

pub(crate) fn project_tokio_command(
    cwd: &Utf8Path,
    command: &[String],
    environment: &ProjectCommandEnvironment,
) -> tokio::process::Command {
    let mut builder = tokio::process::Command::new(&command[0]);
    builder.args(&command[1..]).current_dir(cwd);
    environment.apply_to_tokio_command(&mut builder);
    builder
}

pub(crate) async fn run_check_commands<F>(
    cwd: &Utf8Path,
    commands: &[Vec<String>],
    cancellation_token: &CancellationToken,
    project_environment: &ProjectCommandEnvironment,
    options: CheckRunOptions<'_>,
    mut on_progress: F,
) -> Result<RunChecksResult>
where
    F: FnMut(CheckCommandProgress) -> Result<()>,
{
    let prefix = options.label_prefix;
    if commands.is_empty() {
        return Ok(RunChecksResult {
            passed: true,
            summary: format!("no {prefix} checks configured"),
            commands: Vec::new(),
        });
    }

    let deadline = Instant::now() + options.timeout;
    let process_options = ProcessOptions {
        deadline,
        timeout: options.timeout,
        termination: ProcessTermination::ProcessTree,
    };
    let mut results = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        if command.is_empty() {
            bail!("{prefix} check command cannot be empty");
        }
        if command.iter().any(|part| part.trim().is_empty()) {
            bail!("{prefix} check command arguments cannot be empty");
        }
        if cancellation_token.is_cancelled() {
            bail!("aborted by user");
        }
        let redacted_command = redact_command_args(command);
        let command_display = redacted_command.join(" ");
        on_progress(CheckCommandProgress::Started {
            index,
            command: redacted_command.clone(),
        })?;
        if Instant::now() >= deadline {
            let timeout_message = format!(
                "{prefix} checks timed out after {} seconds",
                options.timeout.as_secs()
            );
            on_progress(CheckCommandProgress::Errored {
                index,
                command: redacted_command.clone(),
                error: timeout_message.clone(),
            })?;
            match options.failure_policy {
                CheckFailurePolicy::PropagateError => bail!("{timeout_message}"),
                CheckFailurePolicy::RecordFailedCommand => {
                    results.push(CheckCommandResult {
                        command: redacted_command,
                        status_code: None,
                        success: false,
                        stdout: String::new(),
                        stderr: timeout_message,
                    });
                    break;
                }
            }
        }
        let mut command_builder = project_tokio_command(cwd, command, project_environment);
        if options.git_non_interactive {
            command_builder.env("GIT_TERMINAL_PROMPT", "0");
        }
        let label = format!("{prefix} check '{command_display}'");
        let output = match run_async_command(
            command_builder,
            label,
            process_options,
            Some(cancellation_token),
        )
        .await
        {
            Ok(output) => output,
            Err(error) if error.downcast_ref::<BoundedProcessTimeout>().is_some() => {
                let timeout = error
                    .downcast_ref::<BoundedProcessTimeout>()
                    .expect("timeout checked above");
                let timeout_message = format!(
                    "{prefix} checks timed out after {} seconds",
                    timeout.timeout.as_secs()
                );
                on_progress(CheckCommandProgress::Errored {
                    index,
                    command: redacted_command.clone(),
                    error: timeout_message.clone(),
                })?;
                match options.failure_policy {
                    CheckFailurePolicy::PropagateError => return Err(anyhow!("{timeout_message}")),
                    CheckFailurePolicy::RecordFailedCommand => {
                        let mut stderr = redact_secrets(&String::from_utf8_lossy(&timeout.stderr));
                        if !stderr.trim().is_empty() {
                            stderr.push('\n');
                        }
                        stderr.push_str(&timeout_message);
                        results.push(CheckCommandResult {
                            command: redacted_command,
                            status_code: None,
                            success: false,
                            stdout: redact_secrets(&String::from_utf8_lossy(&timeout.stdout)),
                            stderr,
                        });
                        break;
                    }
                }
            }
            Err(error) => match options.failure_policy {
                CheckFailurePolicy::PropagateError => {
                    let message = format!("{error:#}");
                    on_progress(CheckCommandProgress::Errored {
                        index,
                        command: redacted_command,
                        error: message,
                    })?;
                    return Err(error);
                }
                CheckFailurePolicy::RecordFailedCommand => {
                    let message = redact_secrets(&format!(
                        "failed to launch {prefix} check '{command_display}': {error:#}"
                    ));
                    on_progress(CheckCommandProgress::Errored {
                        index,
                        command: redacted_command.clone(),
                        error: message.clone(),
                    })?;
                    results.push(CheckCommandResult {
                        command: redacted_command,
                        status_code: None,
                        success: false,
                        stdout: String::new(),
                        stderr: message,
                    });
                    break;
                }
            },
        };
        let success = output.status.success();
        let result = CheckCommandResult {
            command: redacted_command,
            status_code: output.status.code(),
            success,
            stdout: redact_secrets(&String::from_utf8_lossy(&output.stdout)),
            stderr: redact_secrets(&String::from_utf8_lossy(&output.stderr)),
        };
        on_progress(CheckCommandProgress::Finished {
            index,
            result: result.clone(),
        })?;
        results.push(result);
        if options.fail_fast && !success {
            break;
        }
    }
    let passed = results.iter().all(|result| result.success);
    let summary = if passed {
        format!("{} {prefix} check(s) passed", results.len())
    } else {
        let failed = results.iter().filter(|result| !result.success).count();
        format!("{failed} of {} {prefix} check(s) failed", results.len())
    };
    Ok(RunChecksResult {
        passed,
        summary,
        commands: results,
    })
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum TaskCheckReworkRequest<'a> {
    AutomaticFailure {
        check_step: &'a str,
    },
    ExplicitRetry {
        requested_step: &'a str,
    },
    ManualCheckpointRejection {
        check_step: &'a str,
        feedback: &'a str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedCheckRework {
    pub check_step: String,
    pub implement_step: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskCheckReworkOutcome {
    Applied(PreparedCheckRework),
    NotApplicable,
    AutomaticBudgetExhausted(PreparedCheckRework),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueueCheckRework {
    pub check_step: String,
    pub implement_step: String,
}

pub(crate) fn prepare_task_check_rework(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    request: TaskCheckReworkRequest<'_>,
) -> Result<TaskCheckReworkOutcome> {
    match request {
        TaskCheckReworkRequest::AutomaticFailure { check_step } => {
            let Some(prepared) = check_rework_candidate(graph, check_step)? else {
                return Ok(TaskCheckReworkOutcome::NotApplicable);
            };
            if !automatic_check_rework_budget_available(
                store,
                &prepared.check_step,
                &prepared.implement_step,
            )? {
                return Ok(TaskCheckReworkOutcome::AutomaticBudgetExhausted(prepared));
            }
            apply_check_rework(store, metadata, graph, &prepared, true, None, None)?;
            Ok(TaskCheckReworkOutcome::Applied(prepared))
        }
        TaskCheckReworkRequest::ExplicitRetry { requested_step } => {
            if metadata.status != TaskStatus::Blocked {
                return Ok(TaskCheckReworkOutcome::NotApplicable);
            }
            let Some(prepared) = graph.steps().iter().find_map(|step| {
                let step_meta = metadata.step(&step.id)?;
                (step_meta.status == StepStatus::Blocked)
                    .then(|| classify_failed_check(store, graph, &step.id).ok().flatten())
                    .flatten()
            }) else {
                return Ok(TaskCheckReworkOutcome::NotApplicable);
            };
            if requested_step != prepared.check_step && requested_step != prepared.implement_step {
                return Ok(TaskCheckReworkOutcome::NotApplicable);
            }
            apply_check_rework(store, metadata, graph, &prepared, false, None, None)?;
            Ok(TaskCheckReworkOutcome::Applied(prepared))
        }
        TaskCheckReworkRequest::ManualCheckpointRejection {
            check_step,
            feedback,
        } => {
            let Some(prepared) = classify_failed_check(store, graph, check_step)? else {
                return Ok(TaskCheckReworkOutcome::NotApplicable);
            };
            apply_check_rework(
                store,
                metadata,
                graph,
                &prepared,
                false,
                Some(feedback),
                None,
            )?;
            Ok(TaskCheckReworkOutcome::Applied(prepared))
        }
    }
}

pub(crate) fn prepare_queue_check_rework(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    submitted_patch: &Utf8Path,
    checks: &RunChecksResult,
) -> Result<QueueCheckRework> {
    let _execution_lock = store.acquire_execution_lock()?;
    if !matches!(metadata.kind, TaskKind::Workflow) {
        bail!("queue-check rework is only supported for workflow tasks");
    }
    let graph = metadata
        .graph
        .clone()
        .ok_or_else(|| anyhow::anyhow!("workflow task metadata is missing its graph"))?;
    let check_step = queue_rework_check_step(&graph)?;
    let prepared = PreparedCheckRework {
        check_step: check_step.id.clone(),
        implement_step: check_rework_implement_step(&graph, check_step)?,
    };
    let current = store.read_metadata()?;
    anyhow::ensure!(
        current.step_executions == metadata.step_executions && current.status == metadata.status,
        "task changed during delivery checks; retry delivery to check its latest patch"
    );
    *metadata = current;
    save_delivery_rework_patch(
        store,
        metadata,
        &prepared.check_step,
        &prepared.implement_step,
        submitted_patch,
    )?;
    let manifest = resume_tui_launch_manifest(store.root(), restore_task_options(metadata))?;
    write_tui_launch_manifest(store.root(), &manifest)?;
    // Publish Queued together with the replay source and the reset step pointers.
    metadata.set_status(TaskStatus::Queued);
    apply_check_rework(
        store,
        metadata,
        &graph,
        &prepared,
        false,
        None,
        Some(serde_json::to_value(checks)?),
    )?;
    Ok(QueueCheckRework {
        check_step: prepared.check_step,
        implement_step: prepared.implement_step,
    })
}

fn save_delivery_rework_patch(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    checks: &str,
    implement: &str,
    patch_path: &Utf8Path,
) -> Result<()> {
    let execution = store.acquire_execution_for_write(checks, None)?;
    let bytes =
        crate::artifacts::copy_file_atomic(patch_path, execution.delivery_rework_patch_path())?;
    anyhow::ensure!(bytes > 0, "submitted delivery patch is empty");
    metadata
        .step_mut(implement)?
        .retry_state
        .delivery_rework_execution = Some(execution.record().sequence);
    Ok(())
}

/// Older queues recorded the failed checks after Git completed, without pinning its patch.
pub(crate) fn recover_pending_delivery_rework(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    step: &Step,
) -> Result<()> {
    let implement = metadata.step(&step.id).context("missing step metadata")?;
    if step.mode != crate::workflows::types::StepMode::Mutating
        || implement.status != StepStatus::Pending
        || implement.retry_state.delivery_rework_execution.is_some()
    {
        return Ok(());
    }
    let Some(previous) = metadata.latest_step_execution(&step.id) else {
        return Ok(());
    };
    // After a newer Implement starts, its worktree (even an empty diff) is authoritative.
    let Some((git, checks)) = metadata
        .step_executions
        .iter()
        .rev()
        .take_while(|execution| execution.sequence > previous.sequence)
        .find_map(|execution| match &graph.step(&execution.step_id)?.kind {
            StepKind::Tool {
                tool: ToolSpec::Git { checks_step, .. },
            } => Some((execution, checks_step)),
            _ => None,
        })
    else {
        return Ok(());
    };
    if let Some(completed) = git.completed_at
        && metadata
            .latest_step_execution(checks)
            .is_some_and(|check| check.sequence < git.sequence)
        && let Some(rework) = store.latest_check_rework(&step.id)?
        && rework.check_step == *checks
        && rework.requested_at >= completed
    {
        let patch = store.execution(git.sequence)?.patch_path();
        save_delivery_rework_patch(store, metadata, checks, &step.id, &patch)?;
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
    }
    Ok(())
}

pub(crate) fn classify_failed_check(
    store: &ArtifactStore,
    graph: &WorkflowGraph,
    check_step: &str,
) -> Result<Option<PreparedCheckRework>> {
    let Some(prepared) = check_rework_candidate(graph, check_step)? else {
        return Ok(None);
    };
    let Ok(checks_value) = store.read_artifact(&prepared.check_step) else {
        return Ok(None);
    };
    let Ok(checks) = serde_json::from_value::<RunChecksResult>(checks_value) else {
        return Ok(None);
    };
    if checks.passed {
        return Ok(None);
    }
    Ok(Some(prepared))
}

fn check_rework_candidate(
    graph: &WorkflowGraph,
    check_step: &str,
) -> Result<Option<PreparedCheckRework>> {
    let Some(step) = graph.step(check_step) else {
        return Ok(None);
    };
    if !matches!(
        step.kind,
        StepKind::Tool {
            tool: ToolSpec::RunChecks { .. }
        }
    ) {
        return Ok(None);
    }
    let Ok(implement_step) = check_rework_implement_step(graph, step) else {
        return Ok(None);
    };
    Ok(Some(PreparedCheckRework {
        check_step: step.id.clone(),
        implement_step,
    }))
}

fn apply_check_rework(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    prepared: &PreparedCheckRework,
    automatic: bool,
    user_feedback: Option<&str>,
    checks: Option<Value>,
) -> Result<()> {
    let checks = checks
        .map(Ok)
        .unwrap_or_else(|| store.read_artifact(&prepared.check_step))?;
    let mut feedback = user_feedback.unwrap_or_default().trim().to_owned();
    if !metadata.compact_implementation_rework() {
        let report = legacy_checks_rework_feedback(&checks)?;
        if !feedback.is_empty() {
            feedback.push_str("\n\n");
        }
        feedback.push_str(&report);
    }
    store.append_check_rework_from_value(
        &prepared.check_step,
        &prepared.implement_step,
        &feedback,
        automatic,
        checks,
    )?;
    reset_rework_descendants(store, metadata, graph, &prepared.implement_step)
}

fn check_rework_implement_step(graph: &WorkflowGraph, check_step: &Step) -> Result<String> {
    let mut mutating = graph.mutating_ancestor_step_ids(&check_step.id)?;
    if mutating.len() == 1 {
        return Ok(mutating.remove(0));
    }
    bail!(
        "run_checks step '{}' must have exactly one mutating ancestor to request implementation rework; found {}",
        check_step.id,
        mutating.len()
    )
}

pub(crate) fn checks_rework_feedback(rework: &crate::artifacts::CheckRework) -> Result<String> {
    let checks =
        RunChecksResult::deserialize(&rework.checks).context("reading recorded check rework")?;
    let mut parts = Vec::new();
    for text in [rework.feedback.trim(), checks.summary.trim()] {
        if !text.is_empty() {
            parts.push(text.to_owned());
        }
    }
    for command in checks
        .commands
        .into_iter()
        .filter(|command| !command.success)
    {
        let status = command
            .status_code
            .map_or_else(|| "no exit code".to_owned(), |code| format!("exit {code}"));
        let mut report = format!("{} ({status})", shell_words::join(&command.command));
        for (label, output) in [("stdout", command.stdout), ("stderr", command.stderr)] {
            if !output.trim().is_empty() {
                report.push_str(&format!(
                    "\n{label}:\n{}",
                    output.trim_end_matches(['\r', '\n'])
                ));
            }
        }
        parts.push(report);
    }
    Ok(parts.join("\n\n"))
}

fn legacy_checks_rework_feedback(checks: &Value) -> Result<String> {
    let summary = checks
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|summary| !summary.is_empty())
        .unwrap_or("Workflow checks failed.");
    let checks = serde_json::to_string_pretty(checks)?;
    Ok(format!(
        "{summary}\n\nComplete failed checks artifact:\n{checks}"
    ))
}

const MAX_AUTOMATIC_CHECK_REWORKS_PER_TASK: usize = 3;

fn automatic_check_rework_budget_available(
    store: &ArtifactStore,
    check_step: &str,
    implement_step: &str,
) -> Result<bool> {
    let auto_check_reworks = store.automatic_check_reworks_with_sequence()?;
    if auto_check_reworks.len() >= MAX_AUTOMATIC_CHECK_REWORKS_PER_TASK {
        return Ok(false);
    }
    let mut step_reworks = auto_check_reworks
        .into_iter()
        .filter(|(_, rework)| rework.check_step == check_step);
    let latest_review = store
        .review_reworks_with_sequence_for_step(implement_step)?
        .into_iter()
        .max_by(|(left_seq, left), (right_seq, right)| {
            left_seq
                .cmp(right_seq)
                .then_with(|| left.requested_at.cmp(&right.requested_at))
                .then_with(|| left.index.cmp(&right.index))
        });
    let Some((latest_review_seq, latest_review)) = latest_review else {
        return Ok(step_reworks.next().is_none());
    };
    let automatic_in_current_cycle = step_reworks.any(|(check_seq, rework)| {
        let after_by_sequence = matches!(
            (check_seq, latest_review_seq),
            (Some(c_seq), Some(r_seq)) if c_seq > r_seq
        );
        after_by_sequence || rework.requested_at > latest_review.requested_at
    });
    Ok(!automatic_in_current_cycle)
}

pub(crate) fn failed_checks_delivery_queue_warning(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    check_step: &str,
) -> Option<String> {
    let delivers_via_git = graph.steps().iter().any(|step| {
        matches!(
            step.kind,
            StepKind::Tool {
                tool: ToolSpec::Git { .. }
            }
        )
    });
    if !delivers_via_git {
        return None;
    }
    let config_root = GitRepo::discover(&metadata.target)
        .ok()
        .flatten()
        .map(|repo| repo.root)
        .or_else(|| store.storage_base().ok())?;
    let (config, _) = load_forgra_config(&config_root);
    if config.queue.checks.is_empty() {
        return None;
    }
    let artifact = store.read_artifact(check_step).ok()?;
    let checks: RunChecksResult = serde_json::from_value(artifact).ok()?;
    let ToolSpec::RunChecks { commands } = graph.step(check_step)?.tool_spec()? else {
        return None;
    };
    let configured = metadata
        .runtime_options
        .as_ref()
        .and_then(|options| options.run_check_commands_for_step(check_step))
        .unwrap_or(commands);
    let mut overlapping = Vec::new();
    for (command, original) in checks.commands.iter().zip(configured) {
        if !command.success
            && config.queue.checks.contains(original)
            && command.command == redact_command_args(original)
        {
            let rendered = shell_words::join(&command.command);
            if !overlapping.contains(&rendered) {
                overlapping.push(rendered);
            }
        }
    }
    if overlapping.is_empty() {
        return None;
    }
    let listed = overlapping
        .into_iter()
        .map(|cmd| format!("`{cmd}`"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "Delivery will rerun {listed}. If a check fails again, the queue may block delivery or request implementation rework."
    ))
}

fn queue_rework_check_step(graph: &WorkflowGraph) -> Result<&Step> {
    if let Some(final_step) = graph.final_step()
        && let StepKind::Tool {
            tool: ToolSpec::Git { checks_step, .. },
        } = &final_step.kind
    {
        return graph
            .step(checks_step)
            .ok_or_else(|| anyhow::anyhow!("git checks_step '{checks_step}' is missing"));
    }

    if let Some(checks_step) = graph.steps().iter().find_map(|step| {
        if let StepKind::Tool {
            tool: ToolSpec::Git { checks_step, .. },
        } = &step.kind
        {
            graph.step(checks_step)
        } else {
            None
        }
    }) {
        return Ok(checks_step);
    }

    let mut run_checks_steps = graph.steps().iter().filter(|step| {
        matches!(
            step.kind,
            StepKind::Tool {
                tool: ToolSpec::RunChecks { .. }
            }
        )
    });
    let Some(check_step) = run_checks_steps.next() else {
        bail!("workflow graph has no run-checks step for queue-check rework");
    };
    if run_checks_steps.next().is_some() {
        bail!("workflow graph has multiple run-checks steps and no git checks_step");
    }
    Ok(check_step)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TaskChecksMigrationOptions {
    pub apply: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TaskChecksMigrationReport {
    pub applied: bool,
    pub scanned: usize,
    pub updated: usize,
    pub reset: usize,
    pub requeued: usize,
    pub skipped: usize,
}

#[derive(Debug)]
struct PlannedTaskMigration {
    store: ArtifactStore,
    metadata: TaskMetadata,
    old_commands: BTreeMap<String, Option<Vec<Vec<String>>>>,
    reset_steps: Vec<String>,
    commands_changed: bool,
    reset: bool,
    requeued: bool,
}

pub(crate) fn migrate_all_unfinished_checks_from_queue_config(
    base: &Utf8Path,
    options: TaskChecksMigrationOptions,
) -> Result<TaskChecksMigrationReport> {
    if tui_workspace_lock_is_held(base)? {
        bail!("refusing task checks migration while the TUI workspace lock is held");
    }

    let ids = scan_task_ids(base)?;
    let scanned = ids.len();
    let mut skipped = 0;
    let mut loaded = Vec::with_capacity(scanned);
    for id in ids {
        let store = match ArtifactStore::open(base, id) {
            Err(error) if error.is::<crate::artifacts::UnsupportedHarness>() => {
                skipped += 1;
                continue;
            }
            result => result?,
        };
        let metadata = store.read_metadata()?;
        loaded.push((store, metadata));
    }
    let mut execution_locks = Vec::new();
    for (store, metadata) in &loaded {
        if !matches!(&metadata.kind, TaskKind::Workflow) {
            continue;
        }
        let Some(lock) = store.try_acquire_execution_lock()? else {
            bail!(
                "refusing task checks migration while workflow task '{}' has an active execution owner",
                metadata.id
            );
        };
        execution_locks.push(lock);
    }
    if let Some((_, running)) = loaded.iter().find(|(_, metadata)| {
        matches!(&metadata.kind, TaskKind::Workflow) && metadata.status == TaskStatus::Running
    }) {
        bail!(
            "refusing task checks migration while workflow task '{}' is running",
            running.id
        );
    }

    let commands = load_validated_forgra_config(base)?.queue.checks;
    let mut planned = Vec::new();
    for (store, metadata) in loaded {
        match plan_task_migration(store, metadata, &commands)? {
            Some(migration) => planned.push(migration),
            None => skipped += 1,
        }
    }

    let report = TaskChecksMigrationReport {
        applied: options.apply,
        scanned,
        updated: planned.len(),
        reset: planned.iter().filter(|task| task.reset).count(),
        requeued: planned.iter().filter(|task| task.requeued).count(),
        skipped,
    };
    if options.apply {
        for migration in planned {
            apply_task_migration(migration, &commands)?;
        }
    }
    drop(execution_locks);
    Ok(report)
}

fn scan_task_ids(base: &Utf8Path) -> Result<Vec<Uuid>> {
    let root = tasks_root(base);
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for entry in fs::read_dir(&root).with_context(|| format!("reading task directory {root}"))? {
        let entry = entry.with_context(|| format!("reading task directory entry under {root}"))?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(id) = Uuid::parse_str(&name) else {
            continue;
        };
        let path = camino::Utf8PathBuf::from_path_buf(entry.path())
            .map_err(|path| anyhow::anyhow!("task path is not UTF-8: {}", path.display()))?;
        if task_metadata_path(&path).is_file() {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    Ok(ids)
}

fn plan_task_migration(
    store: ArtifactStore,
    mut metadata: TaskMetadata,
    commands: &[Vec<String>],
) -> Result<Option<PlannedTaskMigration>> {
    if !matches!(&metadata.kind, TaskKind::Workflow) || !migration_status(metadata.status) {
        return Ok(None);
    }
    let Some(graph) = metadata.graph.clone() else {
        return Ok(None);
    };
    let check_steps = graph
        .steps()
        .iter()
        .filter(|step| {
            matches!(
                &step.kind,
                StepKind::Tool {
                    tool: ToolSpec::RunChecks { .. }
                }
            )
        })
        .map(|step| step.id.clone())
        .collect::<Vec<_>>();
    if check_steps.is_empty() {
        return Ok(None);
    }

    let mut options = restore_task_options(&metadata);
    let old_commands = check_steps
        .iter()
        .map(|step_id| {
            (
                step_id.clone(),
                options
                    .run_check_commands_for_step(step_id)
                    .map(<[Vec<String>]>::to_vec),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let replacements = check_steps
        .iter()
        .map(|step_id| (step_id.clone(), commands.to_vec()))
        .collect::<BTreeMap<_, _>>();
    let commands_changed = old_commands
        .iter()
        .any(|(step_id, old)| old.as_deref() != replacements.get(step_id).map(Vec::as_slice));
    if commands_changed {
        options.replace_run_check_commands_for_steps(replacements);
        metadata.runtime_options = Some(options);
    }

    let mut reset_steps = BTreeSet::new();
    for check_step in &check_steps {
        reset_steps.extend(metadata.enabled_descendants_inclusive(&graph, check_step)?);
    }
    let reset_steps = reset_steps.into_iter().collect::<Vec<_>>();
    let reset = reset_steps.iter().any(|step_id| {
        metadata.step(step_id).is_some_and(|step| {
            step.status != StepStatus::Pending
                || step.artifact.is_some()
                || step.patch.is_some()
                || step.pending_question.is_some()
                || step.error.is_some()
                || step.started_at.is_some()
                || step.completed_at.is_some()
                || !step.auxiliary_artifacts.is_empty()
                || step.latest_harness_invocation.is_some()
        })
    });
    if reset {
        for step_id in &reset_steps {
            if let Some(step) = metadata.steps.iter_mut().find(|step| step.id == *step_id) {
                step.reset_for_retry();
                step.auxiliary_artifacts.clear();
                step.latest_harness_invocation = None;
            }
        }
    }

    let requeued = metadata.status != TaskStatus::Queued;
    if requeued {
        metadata.set_status(TaskStatus::Queued);
    } else if commands_changed || reset {
        metadata.touch();
    }
    if !(commands_changed || reset || requeued) {
        return Ok(None);
    }

    Ok(Some(PlannedTaskMigration {
        store,
        metadata,
        old_commands,
        reset_steps,
        commands_changed,
        reset,
        requeued,
    }))
}

fn migration_status(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Backlog
            | TaskStatus::Queued
            | TaskStatus::WaitingForDependencies
            | TaskStatus::WaitingForUser
            | TaskStatus::Blocked
            | TaskStatus::Stopped
            | TaskStatus::Failed
    )
}

fn apply_task_migration(migration: PlannedTaskMigration, commands: &[Vec<String>]) -> Result<()> {
    let options = restore_task_options(&migration.metadata);
    let manifest = resume_tui_launch_manifest(migration.store.root(), options)?;
    write_tui_launch_manifest(migration.store.root(), &manifest)?;
    migration
        .store
        .replace_metadata_and_sync_parent_subtask(&migration.metadata)?;
    let audit = serde_json::json!({
        "commands_changed": migration.commands_changed,
        "old_commands": migration.old_commands,
        "new_commands": commands,
        "reset_steps": if migration.reset { migration.reset_steps } else { Vec::new() },
        "requeued": migration.requeued,
    });
    migration
        .store
        .append_history_event(HISTORY_KIND, &serde_json::to_string_pretty(&audit)?, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{
        TaskKind, TaskMetadata, TaskParentSubtask, TaskStorageLayout, TaskSubtaskRef, TaskSubtasks,
        write_json,
    };
    use crate::launch_manifest::{
        TuiLaunchOperation, read_tui_launch_manifest, tui_launch_manifest_path,
    };
    use crate::task_options::TaskOptions;
    use crate::workflows::types::{
        CollectPatchResult, RunChecksResult, Step, StepMode, ToolSpec, WorkflowGraph,
    };
    use camino::Utf8PathBuf;

    fn seed_config(root: &Utf8Path, commands: &[Vec<&str>]) {
        let commands = commands
            .iter()
            .map(|command| {
                command
                    .iter()
                    .map(|arg| (*arg).to_owned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        write_json(
            root.join(".forgra/config.json"),
            &serde_json::json!({ "queue": { "checks": commands } }),
        )
        .unwrap();
    }

    fn seed_task(root: &Utf8Path, status: TaskStatus, old: &[&str]) -> ArtifactStore {
        let implement = Step::tool::<CollectPatchResult>(
            "implement",
            ToolSpec::CollectPatch,
            Vec::new(),
            StepMode::Mutating,
        )
        .unwrap();
        let checks = Step::tool::<RunChecksResult>(
            "checks",
            ToolSpec::RunChecks {
                commands: vec![vec!["old".to_owned()]],
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        let after = Step::tool::<RunChecksResult>(
            "after",
            ToolSpec::RunChecks { commands: vec![] },
            vec!["checks".to_owned()],
            StepMode::ReadOnly,
        )
        .unwrap();
        let graph = WorkflowGraph::new(vec![implement, checks, after]).unwrap();
        let mut metadata =
            TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
        metadata.storage_layout = TaskStorageLayout::ExecutionV1;
        metadata.status = status;
        metadata.steps = graph
            .steps()
            .iter()
            .map(crate::artifacts::StepTaskMetadata::pending)
            .collect();
        metadata.graph = Some(graph);
        metadata.runtime_options = Some(
            TaskOptions::with_run_check_commands([
                (
                    "checks".to_owned(),
                    vec![old.iter().map(|arg| (*arg).to_owned()).collect()],
                ),
                ("after".to_owned(), vec![vec!["other".to_owned()]]),
                ("unrelated".to_owned(), vec![vec!["keep".to_owned()]]),
            ])
            .with_labels(["preserved".to_owned()]),
        );
        ArtifactStore::create(root, &metadata).unwrap()
    }

    #[test]
    fn dry_run_apply_and_rerun_are_audited_and_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        let store = seed_task(&root, TaskStatus::Stopped, &["cargo", "old"]);
        let mut metadata = store.read_metadata().unwrap();
        metadata
            .step_mut("checks")
            .unwrap()
            .mark_failed("failed".to_owned());
        metadata
            .step_mut("after")
            .unwrap()
            .mark_completed("output.json".to_owned());
        metadata
            .step_mut("implement")
            .unwrap()
            .mark_completed("implementation.patch".to_owned());
        store.replace_metadata(&metadata).unwrap();

        let dry = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: false },
        )
        .unwrap();
        assert_eq!((dry.updated, dry.reset, dry.requeued), (1, 1, 1));
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Stopped);

        let applied = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap();
        assert_eq!(
            (applied.updated, applied.reset, applied.requeued),
            (1, 1, 1)
        );
        let migrated = store.read_metadata().unwrap();
        assert_eq!(migrated.status, TaskStatus::Queued);
        assert_eq!(migrated.step("checks").unwrap().status, StepStatus::Pending);
        assert_eq!(migrated.step("after").unwrap().status, StepStatus::Pending);
        assert_eq!(
            migrated.step("implement").unwrap().status,
            StepStatus::Completed
        );
        assert_eq!(
            migrated.step("implement").unwrap().artifact.as_deref(),
            Some("implementation.patch")
        );
        let options = restore_task_options(&migrated);
        assert_eq!(options.labels(), &["preserved"]);
        assert_eq!(
            options.run_check_commands_for_step("checks"),
            Some(&[vec!["cargo".to_owned(), "test".to_owned()]][..])
        );
        assert_eq!(
            options.run_check_commands_for_step("after"),
            Some(&[vec!["cargo".to_owned(), "test".to_owned()]][..])
        );
        assert_eq!(
            options.run_check_commands_for_step("unrelated"),
            Some(&[vec!["keep".to_owned()]][..])
        );
        let manifest = read_tui_launch_manifest(store.root()).unwrap();
        let TuiLaunchOperation::Resume {
            options: manifest_options,
        } = manifest.operation
        else {
            panic!("migrated task should have a resume launch manifest");
        };
        assert_eq!(
            manifest_options.run_check_commands_for_step("checks"),
            Some(&[vec!["cargo".to_owned(), "test".to_owned()]][..])
        );
        assert!(store.root().join("history/event-0001.json").is_file());

        let rerun = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap();
        assert_eq!((rerun.updated, rerun.reset, rerun.requeued), (0, 0, 0));
        assert_eq!(rerun.skipped, 1);
    }

    #[test]
    fn migration_skips_removed_harness_and_updates_supported_unfinished_task() {
        for removed in ["opencode", "claude"] {
            let (_temp, root) = crate::test_support::temp_utf8_dir();
            seed_config(&root, &[vec!["cargo", "test"]]);
            let legacy = seed_task(&root, TaskStatus::Completed, &["old"]);
            let mut saved = serde_json::to_value(legacy.read_metadata().unwrap()).unwrap();
            saved["steps"][0]["harness"] = serde_json::json!(removed);
            let bytes = serde_json::to_vec(&saved).unwrap();
            fs::write(legacy.metadata_path(), &bytes).unwrap();
            let supported = seed_task(&root, TaskStatus::Stopped, &["old"]);
            let report = migrate_all_unfinished_checks_from_queue_config(
                &root,
                TaskChecksMigrationOptions { apply: true },
            )
            .unwrap();
            assert_eq!((report.scanned, report.skipped, report.updated), (2, 1, 1));
            assert_eq!(
                supported.read_metadata().unwrap().status,
                TaskStatus::Queued
            );
            assert_eq!(fs::read(legacy.metadata_path()).unwrap(), bytes);
        }
    }

    #[test]
    fn completed_tasks_are_skipped_and_running_workflows_refuse_the_batch() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        seed_task(&root, TaskStatus::Completed, &["old"]);
        let running = seed_task(&root, TaskStatus::Running, &["old"]);

        let error = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap_err();
        assert!(error.to_string().contains("is running"));
        assert_eq!(running.read_metadata().unwrap().status, TaskStatus::Running);
    }

    #[test]
    fn migrates_every_unfinished_status_and_skips_delivery_and_completed_states() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        for status in [
            TaskStatus::Backlog,
            TaskStatus::Queued,
            TaskStatus::WaitingForDependencies,
            TaskStatus::WaitingForUser,
            TaskStatus::Blocked,
            TaskStatus::Stopped,
            TaskStatus::Failed,
            TaskStatus::CompletedPendingDelivery,
            TaskStatus::Completed,
        ] {
            seed_task(&root, status, &["old"]);
        }

        let report = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: false },
        )
        .unwrap();

        assert_eq!(report.scanned, 9);
        assert_eq!(report.updated, 7);
        assert_eq!(report.skipped, 2);
        assert_eq!(report.requeued, 6);
    }

    #[test]
    fn held_tui_lock_refuses_before_task_changes() {
        use std::fs::OpenOptions;

        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        let store = seed_task(&root, TaskStatus::Stopped, &["old"]);
        let path = root.join(".forgra/tui-owner.lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        file.lock().unwrap();

        let error = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap_err();

        assert!(error.to_string().contains("TUI workspace lock"));
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Stopped);
        file.unlock().unwrap();
    }

    #[test]
    fn active_dependency_waiting_execution_refuses_before_task_changes() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);
        let store = seed_task(&root, TaskStatus::WaitingForDependencies, &["old"]);
        let _execution_lock = store.acquire_execution_lock().unwrap();

        let error = migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap_err();

        assert!(error.to_string().contains("active execution owner"));
        assert_eq!(
            store.read_metadata().unwrap().status,
            TaskStatus::WaitingForDependencies
        );
        assert!(!tui_launch_manifest_path(store.root()).exists());
    }

    #[test]
    fn requeued_subtask_updates_parent_aggregate_status() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        seed_config(&root, &[vec!["cargo", "test"]]);

        let mut parent = TaskMetadata::new(
            "__subtask_group",
            root.clone(),
            None,
            TaskKind::SubtaskGroup {
                title: "parent".to_owned(),
            },
            1,
        );
        parent.status = TaskStatus::Failed;
        let parent_store = ArtifactStore::create(&root, &parent).unwrap();

        let child_store = seed_task(&root, TaskStatus::Failed, &["old"]);
        let mut child = child_store.read_metadata().unwrap();
        child.parent_subtask = Some(TaskParentSubtask {
            parent_task_id: parent.id,
            index: 1,
            total: 1,
            title: "child".to_owned(),
            previous_sibling_id: None,
        });
        child_store.replace_metadata(&child).unwrap();
        parent.subtasks = Some(TaskSubtasks {
            parallel: false,
            children: vec![TaskSubtaskRef {
                task_id: child.id,
                index: 1,
                title: "child".to_owned(),
            }],
        });
        parent_store.replace_metadata(&parent).unwrap();

        migrate_all_unfinished_checks_from_queue_config(
            &root,
            TaskChecksMigrationOptions { apply: true },
        )
        .unwrap();

        assert_eq!(
            child_store.read_metadata().unwrap().status,
            TaskStatus::Queued
        );
        assert_eq!(
            parent_store.read_metadata().unwrap().status,
            TaskStatus::Queued
        );
    }

    #[tokio::test]
    async fn run_check_commands_respects_fail_fast_and_failure_policy() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let environment = ProjectCommandEnvironment::default();
        let cancel = CancellationToken::new();
        let fail_cmd = if cfg!(windows) {
            vec![
                "cmd.exe".to_owned(),
                "/C".to_owned(),
                "exit /b 1".to_owned(),
            ]
        } else {
            vec!["sh".to_owned(), "-c".to_owned(), "exit 1".to_owned()]
        };
        let pass_cmd = if cfg!(windows) {
            vec![
                "cmd.exe".to_owned(),
                "/C".to_owned(),
                "exit /b 0".to_owned(),
            ]
        } else {
            vec!["sh".to_owned(), "-c".to_owned(), "exit 0".to_owned()]
        };
        let commands = vec![fail_cmd, pass_cmd];

        let workflow = run_check_commands(
            &root,
            &commands,
            &cancel,
            &environment,
            CheckRunOptions::workflow(Duration::from_secs(10)),
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(!workflow.passed);
        assert_eq!(workflow.commands.len(), 2);
        assert_eq!(workflow.summary, "1 of 2 workflow check(s) failed");

        let queue = run_check_commands(
            &root,
            &commands,
            &cancel,
            &environment,
            CheckRunOptions::queue(Duration::from_secs(10)),
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(!queue.passed);
        assert_eq!(queue.commands.len(), 1);
        assert_eq!(queue.summary, "1 of 1 queue check(s) failed");

        let missing = vec![vec!["forgra-definitely-missing-binary".to_owned()]];
        assert!(
            run_check_commands(
                &root,
                &missing,
                &cancel,
                &environment,
                CheckRunOptions::workflow(Duration::from_secs(10)),
                |_| Ok(()),
            )
            .await
            .is_err()
        );
        let recorded = run_check_commands(
            &root,
            &missing,
            &cancel,
            &environment,
            CheckRunOptions::queue(Duration::from_secs(10)),
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(!recorded.passed);
        assert_eq!(recorded.commands.len(), 1);
        assert!(recorded.commands[0].stderr.contains("failed to launch"));
    }

    #[test]
    fn classify_failed_check_distinguishes_failed_from_passed_without_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let implement = Step::tool::<CollectPatchResult>(
            "implement",
            ToolSpec::CollectPatch,
            Vec::new(),
            StepMode::Mutating,
        )
        .unwrap();
        let checks = Step::tool::<RunChecksResult>(
            "checks",
            ToolSpec::RunChecks { commands: vec![] },
            vec!["implement".to_owned()],
            StepMode::ReadOnly,
        )
        .unwrap();
        let graph = WorkflowGraph::new(vec![implement, checks]).unwrap();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.graph = Some(graph.clone());
        let store = ArtifactStore::create(&root, &metadata).unwrap();

        store
            .write_artifact(
                "checks",
                &serde_json::json!({
                    "passed": true,
                    "summary": "1 workflow check(s) passed",
                    "commands": []
                }),
                &serde_json::json!({"type": "object"}),
            )
            .unwrap();
        assert_eq!(
            classify_failed_check(&store, &graph, "checks").unwrap(),
            None
        );

        store
            .write_artifact(
                "checks",
                &serde_json::json!({
                    "passed": false,
                    "summary": "1 of 1 workflow check(s) failed",
                    "commands": []
                }),
                &serde_json::json!({"type": "object"}),
            )
            .unwrap();
        assert_eq!(
            classify_failed_check(&store, &graph, "checks").unwrap(),
            Some(PreparedCheckRework {
                check_step: "checks".to_owned(),
                implement_step: "implement".to_owned(),
            })
        );
    }
}
