use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8Path;
use serde::Deserialize;
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::artifacts::{
    ArtifactStore, StepStatus, TaskKind, TaskMetadata, TaskStatus, reset_rework_descendants,
};
use crate::bounded_process::{
    BoundedProcessTimeout, ProcessOptions, ProcessTermination, run_async_command,
};
use crate::git::GitRepo;
use crate::harness_config::load_forgra_config;
use crate::launch_manifest::{resume_tui_launch_manifest, write_tui_launch_manifest};
use crate::log_redaction::{redact_command_args, redact_secrets};
use crate::project_environment::ProjectCommandEnvironment;
use crate::task_options::restore_task_options;
use crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
use crate::workflows::types::{
    RunTestsResult, Step, StepKind, TestCommandResult, ToolSpec, WorkflowGraph,
};

pub(crate) const DEFAULT_TEST_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone)]
pub(crate) enum TestCommandProgress {
    Started {
        index: usize,
        command: Vec<String>,
    },
    Finished {
        index: usize,
        result: TestCommandResult,
    },
    Errored {
        index: usize,
        command: Vec<String>,
        error: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestFailurePolicy {
    PropagateError,
    RecordFailedCommand,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TestRunOptions<'a> {
    pub label_prefix: &'a str,
    pub timeout: Duration,
    pub fail_fast: bool,
    pub git_non_interactive: bool,
    pub failure_policy: TestFailurePolicy,
}

impl TestRunOptions<'static> {
    pub(crate) fn workflow(timeout: Duration) -> Self {
        Self {
            label_prefix: "workflow",
            timeout,
            fail_fast: false,
            git_non_interactive: false,
            failure_policy: TestFailurePolicy::PropagateError,
        }
    }

    pub(crate) fn queue(timeout: Duration) -> Self {
        Self {
            label_prefix: "queue",
            timeout,
            fail_fast: true,
            git_non_interactive: true,
            failure_policy: TestFailurePolicy::RecordFailedCommand,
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
    crate::repo_temp::apply_repo_temp_env_tokio(
        &mut builder,
        Some(cwd),
        crate::repo_temp::RepoTempMode::CreateIfRepo,
    );
    environment.apply_to_tokio_command(&mut builder);
    builder
}

pub(crate) async fn run_test_commands<F>(
    cwd: &Utf8Path,
    commands: &[Vec<String>],
    cancellation_token: &CancellationToken,
    project_environment: &ProjectCommandEnvironment,
    options: TestRunOptions<'_>,
    mut on_progress: F,
) -> Result<RunTestsResult>
where
    F: FnMut(TestCommandProgress) -> Result<()>,
{
    let prefix = options.label_prefix;
    if commands.is_empty() {
        return Ok(RunTestsResult {
            passed: true,
            summary: format!("no {prefix} test commands configured"),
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
            bail!("{prefix} test command cannot be empty");
        }
        if command.iter().any(|part| part.trim().is_empty()) {
            bail!("{prefix} test command arguments cannot be empty");
        }
        if cancellation_token.is_cancelled() {
            bail!("aborted by user");
        }
        let redacted_command = redact_command_args(command);
        let command_display = redacted_command.join(" ");
        on_progress(TestCommandProgress::Started {
            index,
            command: redacted_command.clone(),
        })?;
        if Instant::now() >= deadline {
            let timeout_message = format!(
                "{prefix} tests timed out after {} seconds",
                options.timeout.as_secs()
            );
            on_progress(TestCommandProgress::Errored {
                index,
                command: redacted_command.clone(),
                error: timeout_message.clone(),
            })?;
            match options.failure_policy {
                TestFailurePolicy::PropagateError => bail!("{timeout_message}"),
                TestFailurePolicy::RecordFailedCommand => {
                    results.push(TestCommandResult {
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
        let label = format!("{prefix} test '{command_display}'");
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
                    "{prefix} tests timed out after {} seconds",
                    timeout.timeout.as_secs()
                );
                on_progress(TestCommandProgress::Errored {
                    index,
                    command: redacted_command.clone(),
                    error: timeout_message.clone(),
                })?;
                match options.failure_policy {
                    TestFailurePolicy::PropagateError => return Err(anyhow!("{timeout_message}")),
                    TestFailurePolicy::RecordFailedCommand => {
                        let mut stderr = redact_secrets(&String::from_utf8_lossy(&timeout.stderr));
                        if !stderr.trim().is_empty() {
                            stderr.push('\n');
                        }
                        stderr.push_str(&timeout_message);
                        results.push(TestCommandResult {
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
                TestFailurePolicy::PropagateError => {
                    let message = format!("{error:#}");
                    on_progress(TestCommandProgress::Errored {
                        index,
                        command: redacted_command,
                        error: message,
                    })?;
                    return Err(error);
                }
                TestFailurePolicy::RecordFailedCommand => {
                    let message = redact_secrets(&format!(
                        "failed to launch {prefix} test '{command_display}': {error:#}"
                    ));
                    on_progress(TestCommandProgress::Errored {
                        index,
                        command: redacted_command.clone(),
                        error: message.clone(),
                    })?;
                    results.push(TestCommandResult {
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
        let result = TestCommandResult {
            command: redacted_command,
            status_code: output.status.code(),
            success,
            stdout: redact_secrets(&String::from_utf8_lossy(&output.stdout)),
            stderr: redact_secrets(&String::from_utf8_lossy(&output.stderr)),
        };
        on_progress(TestCommandProgress::Finished {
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
        format!("{} {prefix} test command(s) passed", results.len())
    } else {
        let failed = results.iter().filter(|result| !result.success).count();
        format!(
            "{failed} of {} {prefix} test command(s) failed",
            results.len()
        )
    };
    Ok(RunTestsResult {
        passed,
        summary,
        commands: results,
    })
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum TaskTestReworkRequest<'a> {
    AutomaticFailure {
        tests_step: &'a str,
    },
    ExplicitRetry {
        requested_step: &'a str,
    },
    ManualCheckpointRejection {
        tests_step: &'a str,
        feedback: &'a str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedTestRework {
    pub tests_step: String,
    pub implement_step: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskTestReworkOutcome {
    Applied(PreparedTestRework),
    NotApplicable,
    AutomaticBudgetExhausted(PreparedTestRework),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueueTestRework {
    pub tests_step: String,
    pub implement_step: String,
}

pub(crate) fn prepare_task_test_rework(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    request: TaskTestReworkRequest<'_>,
) -> Result<TaskTestReworkOutcome> {
    match request {
        TaskTestReworkRequest::AutomaticFailure { tests_step } => {
            let Some(prepared) = test_rework_candidate(graph, tests_step)? else {
                return Ok(TaskTestReworkOutcome::NotApplicable);
            };
            if !automatic_test_rework_budget_available(store)? {
                return Ok(TaskTestReworkOutcome::AutomaticBudgetExhausted(prepared));
            }
            apply_test_rework(store, metadata, graph, &prepared, true, None, None)?;
            Ok(TaskTestReworkOutcome::Applied(prepared))
        }
        TaskTestReworkRequest::ExplicitRetry { requested_step } => {
            if metadata.status != TaskStatus::Blocked {
                return Ok(TaskTestReworkOutcome::NotApplicable);
            }
            let Some(prepared) = graph.steps().iter().find_map(|step| {
                let step_meta = metadata.step(&step.id)?;
                (step_meta.status == StepStatus::Blocked)
                    .then(|| classify_failed_test(store, graph, &step.id).ok().flatten())
                    .flatten()
            }) else {
                return Ok(TaskTestReworkOutcome::NotApplicable);
            };
            if requested_step != prepared.tests_step && requested_step != prepared.implement_step {
                return Ok(TaskTestReworkOutcome::NotApplicable);
            }
            apply_test_rework(store, metadata, graph, &prepared, false, None, None)?;
            Ok(TaskTestReworkOutcome::Applied(prepared))
        }
        TaskTestReworkRequest::ManualCheckpointRejection {
            tests_step,
            feedback,
        } => {
            let Some(prepared) = classify_failed_test(store, graph, tests_step)? else {
                return Ok(TaskTestReworkOutcome::NotApplicable);
            };
            apply_test_rework(
                store,
                metadata,
                graph,
                &prepared,
                false,
                Some(feedback),
                None,
            )?;
            Ok(TaskTestReworkOutcome::Applied(prepared))
        }
    }
}

pub(crate) fn prepare_queue_test_rework(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    submitted_patch: &Utf8Path,
    tests: &RunTestsResult,
) -> Result<QueueTestRework> {
    let _execution_lock = store.acquire_execution_lock()?;
    if !matches!(metadata.kind, TaskKind::Workflow) {
        bail!("queue-test rework is only supported for workflow tasks");
    }
    let graph = metadata
        .runtime_graph()
        .ok_or_else(|| anyhow::anyhow!("workflow task metadata is missing its graph"))?;
    let tests_step = queue_rework_tests_step(&graph)?;
    let prepared = PreparedTestRework {
        tests_step: tests_step.id.clone(),
        implement_step: test_rework_implement_step(&graph, tests_step)?,
    };
    let current = store.read_metadata()?;
    anyhow::ensure!(
        current.step_executions == metadata.step_executions && current.status == metadata.status,
        "task changed during delivery tests; retry delivery to check its latest patch"
    );
    *metadata = current;
    save_delivery_rework_patch(
        store,
        metadata,
        &prepared.tests_step,
        &prepared.implement_step,
        submitted_patch,
    )?;
    let manifest = resume_tui_launch_manifest(store.root(), restore_task_options(metadata))?;
    write_tui_launch_manifest(store.root(), &manifest)?;
    // Publish Queued together with the replay source and the reset step pointers.
    metadata.set_status(TaskStatus::Queued);
    apply_test_rework(
        store,
        metadata,
        &graph,
        &prepared,
        false,
        None,
        Some(serde_json::to_value(tests)?),
    )?;
    Ok(QueueTestRework {
        tests_step: prepared.tests_step,
        implement_step: if metadata.workflow_id == PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID {
            metadata.active_implementation().to_owned()
        } else {
            prepared.implement_step
        },
    })
}

fn save_delivery_rework_patch(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    tests: &str,
    implement: &str,
    patch_path: &Utf8Path,
) -> Result<()> {
    let execution = store.acquire_execution_for_write(tests, None)?;
    let bytes =
        crate::artifacts::copy_file_atomic(patch_path, execution.delivery_rework_patch_path())?;
    anyhow::ensure!(bytes > 0, "submitted delivery patch is empty");
    metadata
        .step_mut(implement)?
        .retry_state
        .delivery_rework_execution = Some(execution.record().sequence);
    Ok(())
}

/// Verify the submitted patch reference before acquiring a worktree.
pub(crate) fn validate_delivery_rework(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    step: &Step,
) -> Result<()> {
    let implement = metadata.step(&step.id).context("missing step metadata")?;
    if let Some(sequence) = implement.retry_state.delivery_rework_execution {
        let tests = queue_rework_tests_step(graph)?;
        anyhow::ensure!(
            metadata
                .latest_step_execution(&tests.id)
                .is_some_and(|e| e.sequence == sequence)
                && test_rework_implement_step(graph, tests)? == step.id,
            "stale or mismatched delivery rework execution {sequence} for step {}",
            step.id
        );
        let execution = store.execution(sequence)?;
        let path = execution.delivery_rework_patch_path();
        anyhow::ensure!(
            step.mode == crate::workflows::types::StepMode::Mutating
                && std::fs::metadata(&path)
                    .with_context(|| format!("reading submitted delivery patch {path}"))?
                    .len()
                    > 0,
            "invalid submitted delivery patch {path}"
        );
        return Ok(());
    }
    if step.mode != crate::workflows::types::StepMode::Mutating
        || implement.status != StepStatus::Pending
    {
        return Ok(());
    }
    if implement
        .retry_state
        .rework
        .is_some_and(|r| r.trigger == crate::artifacts::ReworkTrigger::DeliveryTests)
        && implement.attempts == 0
    {
        anyhow::bail!("missing delivery rework execution for step {}", step.id);
    }
    let Some(previous) = metadata.latest_step_execution(&step.id) else {
        return Ok(());
    };
    // After a newer Implement starts, its worktree (even an empty diff) is authoritative.
    let Some((git, tests)) = metadata
        .step_executions
        .iter()
        .rev()
        .take_while(|execution| execution.sequence > previous.sequence)
        .find_map(|execution| match &graph.step(&execution.step_id)?.kind {
            StepKind::Tool {
                tool: ToolSpec::Git { tests_step, .. },
            } => Some((execution, tests_step)),
            _ => None,
        })
    else {
        return Ok(());
    };
    if let Some(completed) = git.completed_at
        && metadata
            .latest_step_execution(tests)
            .is_some_and(|execution| execution.sequence < git.sequence)
        && let Some(rework) = store.latest_test_rework(&step.id)?
        && rework.tests_step == *tests
        && rework.requested_at >= completed
    {
        anyhow::bail!("missing delivery rework execution for step {}", step.id);
    }
    Ok(())
}

pub(crate) fn classify_failed_test(
    store: &ArtifactStore,
    graph: &WorkflowGraph,
    tests_step: &str,
) -> Result<Option<PreparedTestRework>> {
    let Some(prepared) = test_rework_candidate(graph, tests_step)? else {
        return Ok(None);
    };
    let Ok(tests_value) = store.read_artifact(&prepared.tests_step) else {
        return Ok(None);
    };
    let Ok(tests) = serde_json::from_value::<RunTestsResult>(tests_value) else {
        return Ok(None);
    };
    if tests.passed {
        return Ok(None);
    }
    Ok(Some(prepared))
}

fn test_rework_candidate(
    graph: &WorkflowGraph,
    tests_step: &str,
) -> Result<Option<PreparedTestRework>> {
    let Some(step) = graph.step(tests_step) else {
        return Ok(None);
    };
    if !matches!(
        step.kind,
        StepKind::Tool {
            tool: ToolSpec::RunTests { .. }
        }
    ) {
        return Ok(None);
    }
    let Ok(implement_step) = test_rework_implement_step(graph, step) else {
        return Ok(None);
    };
    Ok(Some(PreparedTestRework {
        tests_step: step.id.clone(),
        implement_step,
    }))
}

fn apply_test_rework(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    graph: &WorkflowGraph,
    prepared: &PreparedTestRework,
    automatic: bool,
    user_feedback: Option<&str>,
    tests: Option<Value>,
) -> Result<()> {
    let tests = tests
        .map(Ok)
        .unwrap_or_else(|| store.read_artifact(&prepared.tests_step))?;
    let feedback = user_feedback.unwrap_or_default().trim().to_owned();
    store.append_test_rework_from_value(
        &prepared.tests_step,
        &prepared.implement_step,
        &feedback,
        automatic,
        tests,
    )?;
    let trigger = test_rework_trigger(metadata, &prepared.implement_step);
    reset_rework_descendants(store, metadata, graph, &prepared.implement_step, trigger)
}

pub(crate) fn test_rework_trigger(
    metadata: &TaskMetadata,
    implement_step: &str,
) -> crate::artifacts::ReworkTrigger {
    if metadata
        .step(implement_step)
        .is_some_and(|s| s.retry_state.delivery_rework_execution.is_some())
    {
        crate::artifacts::ReworkTrigger::DeliveryTests
    } else if metadata
        .step("tests")
        .is_some_and(|s| s.retry_state.post_conflict_tests)
    {
        crate::artifacts::ReworkTrigger::GitTests
    } else {
        crate::artifacts::ReworkTrigger::Tests
    }
}

fn test_rework_implement_step(graph: &WorkflowGraph, tests_step: &Step) -> Result<String> {
    let mut mutating = graph.mutating_ancestor_step_ids(&tests_step.id)?;
    if mutating.len() == 1 {
        return Ok(mutating.remove(0));
    }
    bail!(
        "run_tests step '{}' must have exactly one mutating ancestor to request implementation rework; found {}",
        tests_step.id,
        mutating.len()
    )
}

pub(crate) fn tests_rework_feedback(rework: &crate::artifacts::TestRework) -> Result<String> {
    let tests =
        RunTestsResult::deserialize(&rework.tests).context("reading recorded test rework")?;
    let mut parts = Vec::new();
    for text in [rework.feedback.trim(), tests.summary.trim()] {
        if !text.is_empty() {
            parts.push(text.to_owned());
        }
    }
    for command in tests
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

const MAX_AUTOMATIC_TEST_REWORKS_PER_TASK: usize = 3;

pub(crate) const AUTOMATIC_TEST_REWORK_PAUSED_NOTICE: &str =
    "Auto paused after 3 automatic Tests reworks for this task.";

pub(crate) fn tests_checkpoint_notice(question: &str) -> Option<&'static str> {
    question
        .contains(AUTOMATIC_TEST_REWORK_PAUSED_NOTICE)
        .then_some(AUTOMATIC_TEST_REWORK_PAUSED_NOTICE)
}

fn automatic_test_rework_budget_available(store: &ArtifactStore) -> Result<bool> {
    let auto_test_reworks = store.automatic_test_reworks_with_sequence()?;
    Ok(auto_test_reworks.len() < MAX_AUTOMATIC_TEST_REWORKS_PER_TASK)
}

pub(crate) fn failed_tests_delivery_queue_warning(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    tests_step: &str,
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
    if config.queue.tests.is_empty() {
        return None;
    }
    let artifact = store.read_artifact(tests_step).ok()?;
    let tests: RunTestsResult = serde_json::from_value(artifact).ok()?;
    let ToolSpec::RunTests { commands } = graph.step(tests_step)?.tool_spec()? else {
        return None;
    };
    let configured = metadata
        .runtime_options
        .as_ref()
        .and_then(|options| options.run_test_commands_for_step(tests_step))
        .unwrap_or(commands);
    let mut overlapping = Vec::new();
    for (command, original) in tests.commands.iter().zip(configured) {
        if !command.success
            && config.queue.tests.contains(original)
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
        "Delivery will rerun {listed}. If a test command fails again, the queue may block delivery or request implementation rework."
    ))
}

fn queue_rework_tests_step(graph: &WorkflowGraph) -> Result<&Step> {
    if let Some(final_step) = graph.final_step()
        && let StepKind::Tool {
            tool: ToolSpec::Git { tests_step, .. },
        } = &final_step.kind
    {
        return graph
            .step(tests_step)
            .ok_or_else(|| anyhow::anyhow!("git tests_step '{tests_step}' is missing"));
    }

    if let Some(tests_step) = graph.steps().iter().find_map(|step| {
        if let StepKind::Tool {
            tool: ToolSpec::Git { tests_step, .. },
        } = &step.kind
        {
            graph.step(tests_step)
        } else {
            None
        }
    }) {
        return Ok(tests_step);
    }

    let mut run_tests_steps = graph.steps().iter().filter(|step| {
        matches!(
            step.kind,
            StepKind::Tool {
                tool: ToolSpec::RunTests { .. }
            }
        )
    });
    let Some(tests_step) = run_tests_steps.next() else {
        bail!("workflow graph has no run-tests step for queue-test rework");
    };
    if run_tests_steps.next().is_some() {
        bail!("workflow graph has multiple run-tests steps and no git tests_step");
    }
    Ok(tests_step)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflows::types::{CollectPatchResult, StepMode};
    use camino::Utf8PathBuf;

    #[tokio::test]
    async fn run_test_commands_respects_fail_fast_and_failure_policy() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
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

        let workflow = run_test_commands(
            &root,
            &commands,
            &cancel,
            &environment,
            TestRunOptions::workflow(Duration::from_secs(10)),
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(!workflow.passed);
        assert_eq!(workflow.commands.len(), 2);
        assert_eq!(workflow.summary, "1 of 2 workflow test command(s) failed");

        let queue = run_test_commands(
            &root,
            &commands,
            &cancel,
            &environment,
            TestRunOptions::queue(Duration::from_secs(10)),
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(!queue.passed);
        assert_eq!(queue.commands.len(), 1);
        assert_eq!(queue.summary, "1 of 1 queue test command(s) failed");

        let missing = vec![vec!["forgra-definitely-missing-binary".to_owned()]];
        assert!(
            run_test_commands(
                &root,
                &missing,
                &cancel,
                &environment,
                TestRunOptions::workflow(Duration::from_secs(10)),
                |_| Ok(()),
            )
            .await
            .is_err()
        );
        let recorded = run_test_commands(
            &root,
            &missing,
            &cancel,
            &environment,
            TestRunOptions::queue(Duration::from_secs(10)),
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(!recorded.passed);
        assert_eq!(recorded.commands.len(), 1);
        assert!(recorded.commands[0].stderr.contains("failed to launch"));
    }

    #[test]
    fn delivery_rework_requires_the_latest_tests_execution() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let implement = Step::tool::<CollectPatchResult>(
            "implement",
            ToolSpec::CollectPatch,
            vec![],
            StepMode::Mutating,
        )
        .unwrap();
        let tests = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            vec!["implement".into()],
            StepMode::ReadOnly,
        )
        .unwrap();
        let graph = WorkflowGraph::new(vec![implement.clone(), tests]).unwrap();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.set_test_graph(graph.clone());
        metadata.steps = graph
            .steps()
            .iter()
            .map(crate::artifacts::StepTaskMetadata::pending)
            .collect();
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        for attempt in [1, 2] {
            let execution = store
                .acquire_execution_for_write("tests", Some(attempt))
                .unwrap();
            crate::artifacts::write_atomic_text(execution.delivery_rework_patch_path(), "patch")
                .unwrap();
        }
        let mut metadata = store.read_metadata().unwrap();
        for (sequence, valid) in [(1, false), (2, true)] {
            metadata
                .step_mut("implement")
                .unwrap()
                .retry_state
                .delivery_rework_execution = Some(sequence);
            assert_eq!(
                validate_delivery_rework(&store, &metadata, &graph, &implement).is_ok(),
                valid
            );
        }
    }

    #[test]
    fn classify_failed_test_distinguishes_failed_from_passed_without_mutation() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let implement = Step::tool::<CollectPatchResult>(
            "implement",
            ToolSpec::CollectPatch,
            Vec::new(),
            StepMode::Mutating,
        )
        .unwrap();
        let tests = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            vec!["implement".to_owned()],
            StepMode::ReadOnly,
        )
        .unwrap();
        let graph = WorkflowGraph::new(vec![implement, tests]).unwrap();
        let mut metadata = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
        metadata.set_test_graph(graph.clone());
        let store = ArtifactStore::create(&root, &metadata).unwrap();

        store
            .write_artifact(
                "tests",
                &serde_json::json!({
                    "passed": true,
                    "summary": "1 workflow test command(s) passed",
                    "commands": []
                }),
                &serde_json::json!({"type": "object"}),
            )
            .unwrap();
        assert_eq!(classify_failed_test(&store, &graph, "tests").unwrap(), None);

        store
            .write_artifact(
                "tests",
                &serde_json::json!({
                    "passed": false,
                    "summary": "1 of 1 workflow test command(s) failed",
                    "commands": []
                }),
                &serde_json::json!({"type": "object"}),
            )
            .unwrap();
        assert_eq!(
            classify_failed_test(&store, &graph, "tests").unwrap(),
            Some(PreparedTestRework {
                tests_step: "tests".to_owned(),
                implement_step: "implement".to_owned(),
            })
        );
    }

    #[tokio::test]
    async fn run_test_commands_sets_repo_temp_and_honors_project_env_override() {
        let (_temp, repo_root) = crate::test_support::temp_git_repo();
        let expected_tmp = crate::artifacts::tmp_root(&repo_root);
        let cancel = tokio_util::sync::CancellationToken::new();
        let options = TestRunOptions {
            label_prefix: "test",
            timeout: Duration::from_secs(30),
            fail_fast: true,
            git_non_interactive: false,
            failure_policy: TestFailurePolicy::RecordFailedCommand,
        };

        #[cfg(windows)]
        let echo_cmd: Vec<String> = vec![
            "cmd".into(),
            "/c".into(),
            "echo TEMP=%TEMP% TMP=%TMP%".into(),
        ];
        #[cfg(not(windows))]
        let echo_cmd: Vec<String> = vec![
            "sh".into(),
            "-c".into(),
            "printf 'TEMP=%s TMP=%s TMPDIR=%s\\n' \"$TEMP\" \"$TMP\" \"$TMPDIR\"".into(),
        ];

        let default_res = run_test_commands(
            &repo_root,
            std::slice::from_ref(&echo_cmd),
            &cancel,
            &ProjectCommandEnvironment::default(),
            options,
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(default_res.passed, "{default_res:?}");
        let stdout = &default_res.commands[0].stdout;
        assert!(
            stdout.contains(&format!("TEMP={expected_tmp}")),
            "expected repo TEMP in stdout, got: {stdout}"
        );
        assert!(
            stdout.contains(&format!("TMP={expected_tmp}")),
            "expected repo TMP in stdout, got: {stdout}"
        );
        #[cfg(unix)]
        assert!(
            stdout.contains(&format!("TMPDIR={expected_tmp}")),
            "expected repo TMPDIR in stdout, got: {stdout}"
        );

        let override_dir = repo_root.join("custom-override-tmp");
        std::fs::create_dir_all(&override_dir).unwrap();
        let project_env = ProjectCommandEnvironment::for_test_vars(&[
            ("TEMP", override_dir.as_str()),
            ("TMP", override_dir.as_str()),
            #[cfg(unix)]
            ("TMPDIR", override_dir.as_str()),
        ]);
        let override_res = run_test_commands(
            &repo_root,
            std::slice::from_ref(&echo_cmd),
            &cancel,
            &project_env,
            options,
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(override_res.passed, "{override_res:?}");
        let override_stdout = &override_res.commands[0].stdout;
        assert!(
            override_stdout.contains(&format!("TEMP={override_dir}")),
            "explicit project env TEMP must win: {override_stdout}"
        );
        assert!(
            override_stdout.contains(&format!("TMP={override_dir}")),
            "explicit project env TMP must win: {override_stdout}"
        );
    }
}
