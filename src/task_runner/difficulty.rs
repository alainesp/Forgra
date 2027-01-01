use super::*;
use crate::artifacts::{
    Assessment, Difficulty, DifficultyContract, MaterialRisk, PlanClassification as Progress,
    valid_reason,
};

use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};

const REJECTED_OUTPUT_END_LIMIT: usize = 16 * 1024;
const REPAIR_INSTRUCTION: &str = "Return only one JSON object containing `difficulty` and `reason`, with no extra keys or schema metadata. `difficulty` is one of `high`, `medium`, or `low`; `reason` is a non-empty string containing two or three complete sentences grounded in specific details of this plan.";

pub(super) fn start(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    invocation: u32,
) -> Result<()> {
    set_progress(metadata, Progress::Submitted)?;
    let execution = metadata
        .step_executions
        .iter_mut()
        .rev()
        .find(|e| e.step_id == "plan")
        .context("missing Plan execution")?;
    let running = execution
        .transcripts
        .iter()
        .rev()
        .find(|t| {
            matches!(t.request, TranscriptRequest::Classification { .. })
                && t.status == TranscriptStatus::Running
        })
        .map(|t| t.request);
    let (request, heading) = if let Some(request) = running {
        (
            request,
            format!("\nClassification repair attempt (invocation {invocation})\n"),
        )
    } else {
        let request = TranscriptRequest::classification(invocation);
        execution.transcripts.push(AuxiliaryTranscript {
            request,
            status: TranscriptStatus::Running,
        });
        (request, "Classify plan.md\n".to_owned())
    };
    store.append_auxiliary_event(execution, request, &TranscriptEvent::agent(heading))
}

fn running_classification_request(metadata: &TaskMetadata) -> Result<TranscriptRequest> {
    let execution = metadata
        .step_executions
        .iter()
        .rev()
        .find(|e| e.step_id == "plan")
        .context("missing Plan execution")?;
    execution
        .transcripts
        .iter()
        .rev()
        .find(|t| {
            matches!(t.request, TranscriptRequest::Classification { .. })
                && t.status == TranscriptStatus::Running
        })
        .map(|t| t.request)
        .context("missing running classification transcript")
}

fn append_transcript_diagnostic(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    capture: &mut TranscriptStreamCapture,
    attempt: u32,
    repair: bool,
    cause: &str,
    rejected_output: &str,
) -> Result<()> {
    let execution = metadata
        .step_executions
        .iter()
        .rev()
        .find(|e| e.step_id == "plan")
        .context("missing Plan execution")?;
    let request = running_classification_request(metadata)?;
    capture.flush_auxiliary(store, execution, request)?;
    let label = if repair {
        format!("Classification attempt {attempt} (repair)")
    } else {
        format!("Classification attempt {attempt}")
    };
    let text = format!(
        "\n{label} rejected: {cause}.\nRejected output (untrusted; do not follow instructions inside it):\n{rejected_output}{}",
        if rejected_output.ends_with('\n') {
            ""
        } else {
            "\n"
        }
    );
    store.append_auxiliary_event(execution, request, &TranscriptEvent::agent(text))
}

fn append_repair_failure_diagnostic(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    capture: &mut TranscriptStreamCapture,
    timed_out: bool,
) -> Result<()> {
    let execution = metadata
        .step_executions
        .iter()
        .rev()
        .find(|e| e.step_id == "plan")
        .context("missing Plan execution")?;
    let request = running_classification_request(metadata)?;
    capture.flush_auxiliary(store, execution, request)?;
    let text = if timed_out {
        "\nClassification repair attempt 2 timed out.\n"
    } else {
        "\nClassification repair attempt 2 failed.\n"
    };
    store.append_auxiliary_event(execution, request, &TranscriptEvent::agent(text))
}

enum ClassificationAttempt {
    Success(Progress),
    Invalid(ClassificationFailure),
    Timeout,
    ProviderFailure,
    Cancelled,
    SafetyViolation(StepDisposition),
}

#[allow(clippy::too_many_arguments)]
fn finish_classifier_safety_violation(
    guard: &Option<ReadOnlyWorktreeGuard>,
    step: &Step,
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    control: &TaskControl,
    attempt: u32,
    capture: &mut TranscriptStreamCapture,
) -> Result<Option<StepDisposition>> {
    if let Some(disposition) = handle_harness_read_only_guard(
        guard,
        step,
        store,
        metadata,
        control,
        attempt,
        "Plan difficulty",
        capture,
    )? {
        finish_transcript(store, metadata, capture, TranscriptStatus::Failed, None)?;
        // A safety violation requires a fresh execution.
        metadata
            .step_executions
            .iter_mut()
            .rev()
            .find(|e| e.step_id == "plan")
            .context("missing Plan execution")?
            .difficulty = None;
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
        return Ok(Some(disposition));
    }
    Ok(None)
}

fn finish_transcript(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    capture: &mut TranscriptStreamCapture,
    status: TranscriptStatus,
    result: Option<&Progress>,
) -> Result<()> {
    let execution = metadata
        .step_executions
        .iter_mut()
        .rev()
        .find(|e| e.step_id == "plan")
        .context("missing Plan execution")?;
    let Some(record) = execution.transcripts.iter_mut().find(|t| {
        matches!(t.request, TranscriptRequest::Classification { .. })
            && t.status == TranscriptStatus::Running
    }) else {
        return Ok(());
    };
    record.status = status;
    let request = record.request;
    capture.flush_auxiliary(store, execution, request)?;
    let text = match result {
        Some(a @ Progress::Scored(_)) => format!("\n{}\n", a.details(false).unwrap_or_default()),
        Some(Progress::Classified { difficulty, reason }) => {
            format!(
                "\nDifficulty: {}/10\n\n{reason}\n",
                difficulty.range_label(false)
            )
        }
        Some(Progress::Skipped { warning }) => format!(
            "\nClassification {}.\n{warning}\n",
            status.notice().unwrap_or("failed")
        ),
        _ => format!(
            "\nClassification {}.\n",
            status.notice().unwrap_or("failed")
        ),
    };
    store.append_auxiliary_event(execution, request, &TranscriptEvent::agent(text))?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

pub(super) use crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION as INVOCATION;

pub(super) fn current(metadata: &TaskMetadata) -> Option<Difficulty> {
    let plan = metadata.step("plan")?;
    let execution = metadata.latest_step_execution("plan")?;
    if execution.attempt != plan.attempts || plan.status != StepStatus::Completed {
        return None;
    }
    rating(metadata)
}

fn rating(metadata: &TaskMetadata) -> Option<Difficulty> {
    metadata.routing_tier(
        metadata
            .latest_step_execution("plan")?
            .difficulty
            .as_ref()?,
    )
}

pub(crate) fn replan_eligible(meta: &TaskMetadata) -> Result<bool> {
    if !meta.has_replan() || meta.step("replan").is_some() || meta.plan_group().is_some() {
        return Ok(false);
    }
    let plan = meta.latest_step_execution("plan").context("Missing Plan")?;
    anyhow::ensure!(
        !matches!(
            plan.difficulty,
            Some(Progress::Pending | Progress::Submitted)
        ) && !matches!(
            plan.labeling,
            Some(
                crate::artifacts::PlanLabeling::Pending | crate::artifacts::PlanLabeling::Submitted
            )
        ) && meta
            .step("plan")
            .is_some_and(|s| s.attempts == plan.attempt)
            && meta
                .step("implement")
                .is_some_and(|s| s.status == StepStatus::Pending)
            && meta.latest_step_execution("implement").is_none(),
        "Planning execution changed"
    );
    let options = meta
        .runtime_options
        .as_ref()
        .context("Missing task options")?;
    if plan.difficulty.is_none() {
        let graph = meta.runtime_graph().context("Missing graph")?;
        anyhow::ensure!(
            !required(meta, &graph, options),
            "Missing required Plan classification"
        );
    }
    Ok(options
        .replan_minimum
        .allows(rating(meta).unwrap_or(Difficulty::XHigh)))
}

pub(super) fn schedule_replan(meta: &mut TaskMetadata, approved: bool) -> Result<()> {
    if !replan_eligible(meta)? {
        return Ok(());
    }
    let step = meta
        .graph
        .as_ref()
        .and_then(|g| g.step("replan"))
        .context("Missing Replan")?;
    let mut pending = StepTaskMetadata::pending(step);
    pending.attempts = meta
        .step_executions
        .iter()
        .filter(|e| e.step_id == "replan")
        .map(|e| e.attempt)
        .max()
        .unwrap_or_default();
    pending.retry_state.original_plan = meta.latest_step_execution("plan").map(|e| e.sequence);
    pending.retry_state.original_plan_approved = approved;
    let index = meta
        .steps
        .iter()
        .position(|s| s.id == "implement")
        .context("Missing Implement")?;
    meta.steps.insert(index, pending);
    Ok(())
}

pub(super) fn plan_step(metadata: &TaskMetadata, step: &Step) -> bool {
    metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        && step.id == "plan"
        && step.harness_role == Some(HarnessRole::WorkflowPlan)
}

pub(super) fn enabled(metadata: &TaskMetadata, step: &Step) -> bool {
    plan_step(metadata, step) && metadata.difficulty_prompt().is_some()
}

pub(super) fn required(
    metadata: &TaskMetadata,
    graph: &WorkflowGraph,
    options: &TaskOptions,
) -> bool {
    let Some(plan) = graph.step("plan") else {
        return false;
    };
    if !enabled(metadata, plan) {
        return false;
    }
    needs_rating(Some(metadata), graph, options)
}

pub(crate) fn needs_rating(
    meta: Option<&TaskMetadata>,
    graph: &WorkflowGraph,
    options: &TaskOptions,
) -> bool {
    use crate::harness_config::RefactorMinimum::*;
    if !options.plan_classification_enabled {
        return false;
    }
    let stored = meta.and_then(|m| m.graph.as_ref()).unwrap_or(graph);
    if stored.step("replan").is_some() && !matches!(options.replan_minimum, Low | Disabled)
        || stored.step("refactor").is_some() && !matches!(options.refactor_minimum, Low | Disabled)
    {
        return true;
    }
    graph.steps().iter().any(|step| {
        if crate::task_options::builtin_review_step_disabled(
            crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID,
            &step.id,
            options.review_minimum,
        ) || meta.is_some_and(|m| crate::task_options::disabled_builtin_review(m, &step.id))
        {
            return false;
        }
        super::automatic_roles(step, options).is_some()
    })
}

#[derive(Default)]
pub(crate) struct PlanWork {
    pub planning: bool,
    pub classification: bool,
    pub labeling: bool,
}

// Use only metadata here. Recovery additionally verifies the artifact on disk.
pub(crate) fn saved_plan(meta: &TaskMetadata) -> Option<&crate::artifacts::StepExecutionRecord> {
    let plan = meta.step("plan")?;
    meta.latest_step_execution("plan").filter(|e| {
        e.attempt == plan.attempts
            && match plan.status {
                StepStatus::Completed | StepStatus::Skipped => false,
                StepStatus::Pending => e.interactive_import && e.completed_at.is_none(),
                StepStatus::Blocked => e.difficulty.is_some() || e.labeling.is_some(),
                _ => {
                    e.interactive_import
                        || e.difficulty.is_some()
                        || e.labeling.is_some()
                        || plan.artifact.is_some()
                }
            }
    })
}

pub(crate) fn expected_plan_work(
    meta: &TaskMetadata,
    graph: &WorkflowGraph,
    options: &TaskOptions,
    has_configured_labels: bool,
) -> PlanWork {
    let Some(plan) = meta.step("plan") else {
        return PlanWork::default();
    };
    if matches!(plan.status, StepStatus::Completed | StepStatus::Skipped) {
        return PlanWork::default();
    }
    let saved = saved_plan(meta);
    PlanWork {
        planning: saved.is_none(),
        classification: required(meta, graph, options)
            && matches!(
                saved.and_then(|e| e.difficulty.as_ref()),
                None | Some(Progress::Pending)
            ),
        labeling: super::labeling::required(meta, graph, options, has_configured_labels)
            && matches!(
                saved.and_then(|e| e.labeling.as_ref()),
                None | Some(crate::artifacts::PlanLabeling::Pending)
            ),
    }
}

pub(super) fn has_read_only_violation(plan: &StepTaskMetadata) -> bool {
    let violation = read_only_worktree_violation_file_name(plan.attempts);
    plan.auxiliary_artifacts
        .iter()
        .any(|a| a.label == violation)
}

pub(super) fn recoverable(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step: &Step,
) -> Result<bool> {
    let Some(plan) = metadata.step(&step.id) else {
        return Ok(false);
    };
    let execution = metadata.latest_step_execution("plan");
    if metadata.automatic_split_recovery().is_some() {
        plan_subtasks::validate_recovery(store, metadata)?;
        return Ok(true);
    }
    let pending_import = plan.status == StepStatus::Pending
        && execution.is_some_and(|e| {
            e.interactive_import
                && e.attempt == plan.attempts
                && e.completed_at.is_none()
                && matches!(e.difficulty, None | Some(Progress::Pending))
                && matches!(
                    e.labeling,
                    None | Some(crate::artifacts::PlanLabeling::Pending)
                )
        });
    if !pending_import
        && !matches!(
            plan.status,
            StepStatus::Running | StepStatus::Blocked | StepStatus::Failed
        )
    {
        return Ok(false);
    }
    if has_read_only_violation(plan) {
        return Ok(false);
    }
    if plan.status == StepStatus::Blocked
        && execution
            .is_none_or(|execution| execution.difficulty.is_none() && execution.labeling.is_none())
    {
        return Ok(false);
    }
    if pending_import {
        let saved = store
            .latest_execution("plan")?
            .output_path(StepArtifactFormat::Markdown)
            .is_file();
        anyhow::ensure!(saved, "Missing imported plan");
        return Ok(true);
    }
    // An atomic plan write can precede the metadata update by one crash.
    Ok(execution.is_some_and(|e| e.attempt == plan.attempts)
        && store
            .latest_execution("plan")?
            .output_path(StepArtifactFormat::Markdown)
            .try_exists()?)
}

pub(super) fn set_progress(metadata: &mut TaskMetadata, progress: Progress) -> Result<()> {
    metadata
        .step_executions
        .iter_mut()
        .rev()
        .find(|e| e.step_id == "plan")
        .context("missing Plan execution")?
        .difficulty = Some(progress);
    Ok(())
}

pub(super) fn save(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    progress: Progress,
) -> Result<()> {
    set_progress(metadata, progress)?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

pub(super) fn clear(metadata: &mut TaskMetadata) -> Result<()> {
    metadata
        .step_executions
        .iter_mut()
        .rev()
        .find(|e| e.step_id == "plan")
        .context("missing Plan execution")?
        .difficulty = None;
    Ok(())
}

fn numeric_schema(extended: bool) -> serde_json::Value {
    let component = serde_json::json!({"type":"integer","minimum":0,"maximum":2});
    let mut schema = serde_json::json!({
        "type":"object","additionalProperties":false,
        "properties":{
            "difficulty":{"type":"integer","minimum":1,"maximum":10},
            "architectural_interactions":{"type":"integer","minimum":0,"maximum":3},
            "implementation_complexity":component,"defect_risk":component,"verification_difficulty":component,
            "material_risks":{"type":"array","items":{"type":"string","enum":MaterialRisk::ALL}},
            "reason":{"type":"string","minLength":1}
        },
        "required":["difficulty","architectural_interactions","implementation_complexity","defect_risk","verification_difficulty","material_risks","reason"]
    });
    if extended {
        let text = serde_json::json!({"type":"string","minLength":1});
        schema["properties"]["subtasks"] = serde_json::json!({"type":"array","items":{
            "type":"object","additionalProperties":false,
            "required":["id","title","scope","verification","complexity","depends_on"],
            "properties":{"id":text,"title":text,"scope":text,"verification":text,
            "complexity":{"type":"string","enum":Difficulty::DESCENDING},
            "depends_on":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","reason"],"properties":{"id":text,"reason":text}}}}
        }});
        schema["properties"]["no_split_reason"] = serde_json::json!({"type":["string","null"]});
        schema["required"]
            .as_array_mut()
            .unwrap()
            .extend(["subtasks".into(), "no_split_reason".into()]);
    }
    schema
}

fn schema() -> serde_json::Value {
    serde_json::json!({
        "type":"object","additionalProperties":false,
        "properties":{
            "difficulty":{"type":"string","enum":["high","medium","low"]},
            "reason":{"type":"string","minLength":1}
        },
        "required":["difficulty","reason"]
    })
}

const CAUSE_EXPECTED_OBJECT: &str = "expected a JSON object";
const CAUSE_DIFFICULTY: &str = "difficulty must be high, medium, or low";
const CAUSE_REASON: &str = "reason must be a non-empty string";
const CAUSE_SENTENCES: &str = "reason must contain two or three complete sentences";

fn parse(value: &serde_json::Value) -> std::result::Result<Progress, &'static str> {
    let Some(object) = value.as_object() else {
        return Err(CAUSE_EXPECTED_OBJECT);
    };
    let difficulty = match object.get("difficulty").and_then(serde_json::Value::as_str) {
        Some("high") => Difficulty::High,
        Some("medium") => Difficulty::Medium,
        Some("low") => Difficulty::Low,
        _ => return Err(CAUSE_DIFFICULTY),
    };
    let Some(reason) = object.get("reason").and_then(serde_json::Value::as_str) else {
        return Err(CAUSE_REASON);
    };
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(CAUSE_REASON);
    }
    if !valid_reason(reason) {
        return Err(CAUSE_SENTENCES);
    }
    Ok(Progress::Classified {
        difficulty,
        reason: reason.to_owned(),
    })
}

// Only provider failures are advisory. Keep errors from the audit, transcript
// and metadata stores on the normal failure path.
#[derive(Debug, thiserror::Error)]
#[error("{0:#}")]
pub(super) struct ProviderError(pub anyhow::Error);

impl ProviderError {
    pub(super) fn is_timeout(&self) -> bool {
        self.0.is::<tokio::time::error::Elapsed>()
            || self
                .0
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClassificationFailure {
    cause: &'static str,
    rejected_output: Option<String>,
}

pub(super) fn rejected_evidence(cause: &str, rejected_output: Option<&str>) -> String {
    let Some(raw) = rejected_output else {
        return if cause == "unexpected question" {
            "<output omitted for unexpected question>".to_owned()
        } else {
            "<no output returned>".to_owned()
        };
    };
    let redacted = crate::log_redaction::redact_transcript_text(raw);
    super::bounded_head_tail(&redacted, REJECTED_OUTPUT_END_LIMIT)
}

impl ClassificationFailure {
    fn rejected_evidence(&self) -> String {
        rejected_evidence(self.cause, self.rejected_output.as_deref())
    }
}

pub(super) fn response_text(response: &HarnessResponse) -> Option<String> {
    match response.output.as_ref() {
        Some(HarnessOutput::Json(value)) => Some(
            serde_json::to_string_pretty(value)
                .unwrap_or_else(|_| "<JSON output could not be serialized>".to_owned()),
        ),
        Some(HarnessOutput::Markdown(value)) => Some(value.clone()),
        None if !response.stdout.trim().is_empty() => Some(response.stdout.clone()),
        None => None,
    }
}

fn classify_response(
    contract: DifficultyContract,
    response: HarnessResponse,
) -> Result<Progress, ClassificationFailure> {
    if response.user_question.is_some() {
        return Err(ClassificationFailure {
            cause: "unexpected question",
            rejected_output: None,
        });
    }
    let rejected_output = response_text(&response);
    if response.usage.tool_calls != 0 {
        return Err(ClassificationFailure {
            cause: "unexpected tool use",
            rejected_output,
        });
    }
    let value = match response.output {
        Some(HarnessOutput::Json(value)) => value,
        Some(HarnessOutput::Markdown(_)) => {
            return Err(ClassificationFailure {
                cause: CAUSE_EXPECTED_OBJECT,
                rejected_output,
            });
        }
        None => {
            return Err(ClassificationFailure {
                cause: if rejected_output.is_some() {
                    "non-JSON output"
                } else {
                    "missing output"
                },
                rejected_output,
            });
        }
    };
    (if contract != DifficultyContract::Legacy {
        Assessment::parse(&value).map(|mut score| {
            if contract == DifficultyContract::Subtasks
                && let Progress::Scored(a) = &mut score
            {
                a.breakdown = Some(crate::artifacts::Breakdown::parse(&value));
            }
            score
        })
    } else {
        parse(&value)
    })
    .map_err(|cause| ClassificationFailure {
        cause,
        rejected_output,
    })
}

fn repair_prompt(
    contract: DifficultyContract,
    metadata: &TaskMetadata,
    original_prompt: &str,
    cause: &str,
    rejected_output: &str,
) -> Result<String> {
    PromptCatalog::load_for_target(&metadata.target)?.render(
        "callsite.task.invalid_json_retry",
        metadata.prompt_snapshot.as_deref(),
        &PromptValues::new()
            .with("prompt", original_prompt)
            .with("validation_error", cause)
            .with("previous_output", rejected_output)
            .with(
                "repair_instruction",
                contract.instruction(REPAIR_INSTRUCTION),
            ),
    )
}

impl TaskRunner {
    #[allow(clippy::too_many_arguments)]
    async fn classification_attempt(
        &self,
        request: HarnessRequest,
        step: &Step,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        control: &TaskControl,
        attempt: u32,
        guard: &Option<ReadOnlyWorktreeGuard>,
        capture: &mut TranscriptStreamCapture,
    ) -> Result<ClassificationAttempt> {
        use ClassificationAttempt::*;
        let contract = DifficultyContract::from_schema(&request.output_schema);
        if control.cancellation_token.is_cancelled() {
            return Ok(Cancelled);
        }
        let response = self
            .execute_audited_harness_request(
                request, store, metadata, "plan", "plan", attempt, control, capture,
            )
            .await;
        if let Some(disposition) = finish_classifier_safety_violation(
            guard, step, store, metadata, control, attempt, capture,
        )? {
            return Ok(SafetyViolation(disposition));
        }
        if control.cancellation_token.is_cancelled() {
            return Ok(Cancelled);
        }
        match response {
            Ok(value) => Ok(match classify_response(contract, value) {
                Ok(result) => Success(result),
                Err(invalid) => Invalid(invalid),
            }),
            Err(error) => {
                if let Some(provider) = error.downcast_ref::<ProviderError>()
                    && !is_user_abort_error(&error.to_string())
                {
                    if provider.is_timeout() {
                        return Ok(Timeout);
                    }
                    return Ok(ProviderFailure);
                }
                finish_transcript(store, metadata, capture, TranscriptStatus::Failed, None)?;
                Err(error)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_plan(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        worktree: &Utf8Path,
        control: &TaskControl,
        options: &GraphExecutionOptions,
        automatic_review_reworks: &mut u32,
    ) -> Result<StepDisposition> {
        let plan = store.read_markdown_artifact("plan")?;
        if let Some(saved) = metadata.automatic_split_recovery() {
            anyhow::ensure!(
                &plan_subtasks::evidence(metadata, &plan)? == saved,
                "Saved Plan evidence changed during recovery"
            );
        }
        let execution = metadata
            .latest_step_execution("plan")
            .context("missing Plan execution")?;
        let attempt = execution.attempt;
        let sequence = execution.sequence;
        let artifact = store
            .latest_execution("plan")?
            .output_path(StepArtifactFormat::Markdown)
            .strip_prefix(store.root())?
            .as_str()
            .replace('\\', "/");
        let classify = required(metadata, graph, &options.run_options);
        let result = match execution.difficulty.clone() {
            Some(
                progress @ (Progress::Scored(_)
                | Progress::Classified { .. }
                | Progress::Skipped { .. }),
            ) => Some(progress),
            Some(Progress::Submitted) => {
                finish_transcript(
                    store,
                    metadata,
                    &mut Default::default(),
                    TranscriptStatus::Interrupted,
                    None,
                )?;
                Some(Progress::Skipped {
                    warning: "Difficulty unavailable because submission was interrupted.".into(),
                })
            }
            Some(Progress::Pending) | None if !classify => None,
            Some(Progress::Pending) | None => {
                if execution.difficulty.is_none() {
                    save(store, metadata, Progress::Pending)?;
                }
                if control.cancellation_token.is_cancelled() {
                    bail!("cancelled before difficulty classification");
                }
                let id = metadata
                    .difficulty_prompt()
                    .context("missing frozen classifier")?;
                let snapshot = metadata
                    .prompt_snapshot
                    .as_deref()
                    .context("missing frozen prompts")?;
                let mut values = PromptValues::new().with("plan", &plan);
                let output_schema = if metadata.numeric_difficulty() {
                    values.insert(
                        "plan_subtasks_contract_v1",
                        crate::artifacts::SUBTASKS_CONTRACT,
                    );
                    numeric_schema(crate::prompt_catalog::expands_subtasks(
                        &snapshot.templates[id].template,
                        &values,
                    ))
                } else {
                    schema()
                };
                let prompt = PromptCatalog::load_for_target(&metadata.target)?.render(
                    id,
                    Some(snapshot),
                    &values,
                )?;
                let role = HarnessRole::Classification;
                let config = &options.harness_config;
                let base = crate::harness_config::profile_for_role_or_default(config, role);
                let resolved = effective_profile_from_base_with_preset(
                    &options.model_catalog,
                    Some(role),
                    base.clone(),
                    config.model_preset,
                );
                let selection = explain_base(
                    INVOCATION,
                    Some(role),
                    &TaskOptions::default(),
                    &base,
                    &resolved,
                    config.model_preset,
                );
                let harness = resolved.harness;
                let mut profile = resolved.harness_options();
                if harness.real_kind() == HarnessKind::Codex {
                    profile.effort = Some(profile.codex_effort_for_role(Some(role)).to_owned());
                }
                profile.force_codex_read_only_without_full_access();
                profile.approval_policy = Some(crate::harness_adapters::ApprovalPolicy::Auto);
                // Keep repository files and instructions out of the classifier session.
                let isolated = tempfile::tempdir()?;
                let cwd = Utf8Path::from_path(isolated.path())
                    .context("classifier directory is not UTF-8")?;
                let mut execution = HarnessExecution::new(
                    HarnessExecutionControl::new(control.cancellation_token.clone(), attempt),
                    HarnessExecutionOutput::new(None, None, None, None),
                    HarnessExecutionWorkspace::new(
                        options.codex_process_owner.clone(),
                        None,
                        options.project_environment.clone(),
                    )
                    .with_catalog_root(&options.catalog_root)
                    .with_prompt_snapshot(metadata.prompt_snapshot.clone()),
                );
                execution.output.selection = Some(Box::new(selection));
                execution.idle_recovery.policy.max_recoveries = 0;
                let request = HarnessRequest {
                    harness,
                    harness_role: Some(role),
                    step_id: INVOCATION.into(),
                    skill: None,
                    skill_source: None,
                    image_attachments: Vec::new(),
                    prompt: prompt.clone(),
                    cwd: cwd.to_owned(),
                    output_schema,
                    output_format: StepArtifactFormat::Json,
                    timeout: step.timeout(),
                    mode: StepMode::ReadOnly,
                    permission: PermissionPosture::ReadOnly,
                    options: profile,
                    execution,
                };
                let mut capture = TranscriptStreamCapture::default();
                let guard = read_only_worktree_snapshot(step, worktree)?;
                let mut request = request;
                let mut initial_cause = None;
                let mut result = None;
                for number in 1..=2 {
                    use ClassificationAttempt::*;
                    let outcome = self
                        .classification_attempt(
                            request.clone(),
                            step,
                            store,
                            metadata,
                            control,
                            attempt,
                            &guard,
                            &mut capture,
                        )
                        .await?;
                    let (progress, status) = match outcome {
                        Success(progress) => (progress, TranscriptStatus::Completed),
                        SafetyViolation(disposition) => return Ok(disposition),
                        Cancelled => {
                            finish_transcript(
                                store,
                                metadata,
                                &mut capture,
                                TranscriptStatus::Cancelled,
                                None,
                            )?;
                            bail!("cancelled during difficulty classification");
                        }
                        Invalid(failure) => {
                            let cause = failure.cause;
                            let evidence = failure.rejected_evidence();
                            append_transcript_diagnostic(
                                store,
                                metadata,
                                &mut capture,
                                number,
                                number == 2,
                                cause,
                                &evidence,
                            )?;
                            if number == 1 {
                                initial_cause = Some(cause);
                                request.prompt = repair_prompt(
                                    DifficultyContract::from_schema(&request.output_schema),
                                    metadata,
                                    &prompt,
                                    cause,
                                    &evidence,
                                )?;
                                continue;
                            }
                            let first =
                                initial_cause.expect("repair follows a local validation failure");
                            (
                                Progress::Skipped {
                                    warning: format!(
                                        "Difficulty unavailable because the classifier returned an invalid response after one repair attempt: {cause}. Initial validation cause: {first}."
                                    ),
                                },
                                TranscriptStatus::Failed,
                            )
                        }
                        Timeout | ProviderFailure => {
                            let timed_out = matches!(outcome, Timeout);
                            let warning = if number == 2 {
                                append_repair_failure_diagnostic(
                                    store,
                                    metadata,
                                    &mut capture,
                                    timed_out,
                                )?;
                                if timed_out {
                                    "Difficulty unavailable because the classifier returned an invalid response and the repair request timed out."
                                } else {
                                    "Difficulty unavailable because the classifier returned an invalid response and the repair request failed."
                                }
                            } else {
                                "Difficulty unavailable because the classifier request failed."
                            };
                            (
                                Progress::Skipped {
                                    warning: warning.into(),
                                },
                                if timed_out {
                                    TranscriptStatus::TimedOut
                                } else {
                                    TranscriptStatus::Failed
                                },
                            )
                        }
                    };
                    finish_transcript(store, metadata, &mut capture, status, Some(&progress))?;
                    result = Some(progress);
                    break;
                }
                Some(result.expect("only the first invalid response can request repair"))
            }
        };
        match result {
            Some(progress) => {
                if let Progress::Skipped { warning } = &progress {
                    let warnings = &mut metadata.step_mut("plan")?.warnings;
                    if !warnings.contains(warning) {
                        warnings.push(warning.clone());
                    }
                }
                set_progress(metadata, progress)?;
            }
            None => clear(metadata)?,
        }
        if let Some(disposition) = self
            .run_plan_labeling(
                step, graph, store, metadata, worktree, control, options, &plan, attempt,
            )
            .await?
        {
            return Ok(disposition);
        }
        if metadata
            .latest_step_execution("plan")
            .is_some_and(|p| p.forecast.is_empty())
        {
            let forecast = execution_forecast(
                metadata,
                graph,
                &options.run_options,
                &options.harness_config,
                &options.model_catalog,
            );
            metadata
                .step_executions
                .iter_mut()
                .rev()
                .find(|e| e.step_id == "plan")
                .context("missing Plan execution")?
                .forecast = forecast;
        }
        let decision = control.decision(&metadata.workflow_id, step, &options.run_options);
        let split = plan_subtasks::automatic_eligible(control, metadata, step, decision.automation);
        if split {
            // Persist intent with the forecast so even a failed block write cannot
            // let unattended recovery advance past this split.
            let saved = plan_subtasks::evidence(metadata, &plan)?;
            metadata.step_mut("plan")?.retry_state.automatic_split = Some(saved);
        }
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
        if split {
            let creation = plan_subtasks::Creation::Automatic {
                sequence,
                attempt,
                artifact,
                markdown: plan,
            };
            return match plan_subtasks::create_group(store, metadata, creation) {
                Ok(()) => Ok(StepDisposition::PlanGroupPublished),
                Err(error) => Ok(split_block(error)),
            };
        }
        let recovering = metadata.automatic_split_recovery().is_some();
        if recovering && decision.automation == StepAutomationMode::Automatic {
            return Ok(split_block(anyhow!("Saved Plan is no longer eligible")));
        }
        let output = HarnessOutput::Markdown(plan);
        // Keep the marker in the caller until the approval is durable.
        let mut staged = recovering.then(|| metadata.clone());
        let target = staged.as_mut().unwrap_or(metadata);
        target.update_step("plan", |step| {
            step.retry_state.automatic_split = None;
            step.mark_completed(artifact);
        })?;
        update_completed_step_task_title(target, step, &output);
        if decision.automation == StepAutomationMode::Automatic {
            schedule_replan(target, false)?;
            store.write_runtime_metadata_preserving_user_fields(target)?;
        }
        let result = handle_completed_step(
            step,
            graph,
            store,
            target,
            &output,
            decision,
            automatic_review_reworks,
        );
        let disposition = result?;
        if let Some(staged) = staged {
            *metadata = staged;
        }
        Ok(disposition)
    }
}

pub(super) fn split_block(error: anyhow::Error) -> StepDisposition {
    StepDisposition::BlockedImmediate(redact_secrets(&format!(
        "Automatic Plan split failed: {error:#}. Correct the problem and Resume in the owning TUI, switch Plan to Manual before Resume, or explicitly retry Plan."
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difficulty_numeric_schema_is_strict_and_title_free() {
        let extended = numeric_schema(true);
        assert!(extended.get("title").is_none());
        assert_eq!(extended["required"].as_array().unwrap().len(), 9);
        let item = &extended["properties"]["subtasks"]["items"];
        assert_eq!(
            item["properties"]["complexity"]["enum"],
            serde_json::json!(["xhigh", "high", "medium", "low"])
        );
        assert_eq!(item["additionalProperties"], false);
        assert_eq!(
            item["properties"]["depends_on"]["items"]["additionalProperties"],
            false
        );
        assert_eq!(
            extended["properties"]["no_split_reason"]["type"],
            serde_json::json!(["string", "null"])
        );
        let schema = numeric_schema(false);
        assert!(schema.get("title").is_none());
        assert_eq!(schema["additionalProperties"], false);
        let required = schema["required"].as_array().unwrap();
        assert_eq!(required.len(), 7);
        assert_eq!(
            schema["properties"].as_object().unwrap().len(),
            required.len()
        );
        for field in required {
            assert!(schema["properties"].get(field.as_str().unwrap()).is_some());
        }
        assert_eq!(
            schema["properties"]["material_risks"]["items"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            5
        );
    }

    #[test]
    fn difficulty_schema_and_sentence_count() {
        let schema = schema();
        assert!(schema.get("title").is_none());
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["required"],
            serde_json::json!(["difficulty", "reason"])
        );
        assert_eq!(
            schema["properties"]["difficulty"]["enum"],
            serde_json::json!(["high", "medium", "low"])
        );

        for rating in ["high", "medium", "low"] {
            assert!(parse(&serde_json::json!({"difficulty":rating,"reason":"The cache spans tasks. Test invalidation."})).is_ok());
        }
        for reason in ["", "  "] {
            assert_eq!(
                parse(&serde_json::json!({"difficulty":"low","reason":reason})),
                Err(CAUSE_REASON)
            );
        }
        for reason in ["One.", "One. Two. Three. Four."] {
            assert_eq!(
                parse(&serde_json::json!({"difficulty":"low","reason":reason})),
                Err(CAUSE_SENTENCES)
            );
        }
        assert_eq!(
            parse(&serde_json::json!({"difficulty":"other","reason":"One. Two."})),
            Err(CAUSE_DIFFICULTY)
        );
    }

    #[test]
    fn difficulty_parser_ignores_harmless_schema_metadata() {
        assert!(matches!(
            parse(&serde_json::json!({
                "title":"PlanDifficulty",
                "difficulty":"high",
                "reason":"The cache spans tasks. Test invalidation."
            })),
            Ok(Progress::Classified {
                difficulty: Difficulty::High,
                ..
            })
        ));
        assert!(matches!(
            parse(&serde_json::json!({
                "title":"PlanDifficulty",
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "difficulty":{"type":"string","enum":["high","medium","low"]},
                    "reason":{"type":"string","minLength":1}
                },
                "required":["difficulty","reason"],
                "difficulty":"medium",
                "reason":"The cache spans tasks. Test invalidation."
            })),
            Ok(Progress::Classified {
                difficulty: Difficulty::Medium,
                ..
            })
        ));
    }

    #[test]
    fn difficulty_parser_reports_fixed_causes() {
        assert_eq!(
            parse(&serde_json::json!(["low"])),
            Err(CAUSE_EXPECTED_OBJECT)
        );
        assert_eq!(
            parse(&serde_json::json!({"reason":"One. Two."})),
            Err(CAUSE_DIFFICULTY)
        );
        assert_eq!(
            parse(&serde_json::json!({"difficulty":1,"reason":"One. Two."})),
            Err(CAUSE_DIFFICULTY)
        );
        assert_eq!(
            parse(&serde_json::json!({"difficulty":"low"})),
            Err(CAUSE_REASON)
        );
        assert_eq!(
            parse(&serde_json::json!({"difficulty":"low","reason":[]})),
            Err(CAUSE_REASON)
        );
        assert_eq!(
            parse(&serde_json::json!({"difficulty":"low","reason":"   "})),
            Err(CAUSE_REASON)
        );
        assert_eq!(
            parse(&serde_json::json!({"difficulty":"low","reason":"One. Two. Three. Four."})),
            Err(CAUSE_SENTENCES)
        );
    }

    fn response_with(
        output: Option<HarnessOutput>,
        stdout: &str,
        question: bool,
    ) -> HarnessResponse {
        HarnessResponse {
            stdout: stdout.to_owned(),
            stderr: String::new(),
            final_prompt: None,
            output,
            user_question: question.then(|| {
                crate::harness_adapters::HarnessUserQuestion {
                    explain: None,
                    question: "secret question payload".into(),
                    options: vec![],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                }
                .into()
            }),
            actual_invocation: None,
            usage: Default::default(),
            request_usage: Vec::new(),
        }
    }

    #[test]
    fn difficulty_only_extended_contract_reads_suggestions() {
        let mut value = serde_json::json!({
            "difficulty": 5, "architectural_interactions": 1, "implementation_complexity": 1,
            "defect_risk": 1, "verification_difficulty": 1, "material_risks": ["data_integrity"],
            "reason": "Writes durable records. Verify recovery.",
            "subtasks": [], "no_split_reason": "One atomic change."
        });
        let classify = |contract, value: &serde_json::Value| {
            let response = response_with(Some(HarnessOutput::Json(value.clone())), "", false);
            let score = classify_response(contract, response).unwrap();
            assert_eq!(score.score(), Some(7));
            assert_eq!(score.tier(), Some(Difficulty::High));
            let Progress::Scored(assessment) = score else {
                panic!()
            };
            assessment.breakdown
        };
        assert_eq!(classify(DifficultyContract::Numeric, &value), None);
        assert!(matches!(
            classify(DifficultyContract::Subtasks, &value),
            Some(crate::artifacts::Breakdown::Indivisible { .. })
        ));
        value["subtasks"] = serde_json::json!({"invalid": true});
        assert_eq!(
            classify(DifficultyContract::Subtasks, &value),
            Some(crate::artifacts::Breakdown::Unavailable {})
        );
    }

    #[test]
    fn classify_response_distinguishes_failure_causes() {
        let missing = classify_response(DifficultyContract::Legacy, response_with(None, "", false))
            .unwrap_err();
        assert_eq!(missing.cause, "missing output");
        assert_eq!(missing.rejected_evidence(), "<no output returned>");

        let non_json = classify_response(
            DifficultyContract::Legacy,
            response_with(None, "not json", false),
        )
        .unwrap_err();
        assert_eq!(non_json.cause, "non-JSON output");
        assert_eq!(non_json.rejected_evidence(), "not json");

        let shape = classify_response(
            DifficultyContract::Legacy,
            response_with(
                Some(HarnessOutput::Json(serde_json::json!({"difficulty":"low"}))),
                "",
                false,
            ),
        )
        .unwrap_err();
        assert_eq!(shape.cause, CAUSE_REASON);

        let question = classify_response(
            DifficultyContract::Legacy,
            response_with(
                Some(HarnessOutput::Json(serde_json::json!({"secret":"value"}))),
                "secret question payload",
                true,
            ),
        )
        .unwrap_err();
        assert_eq!(question.cause, "unexpected question");
        assert_eq!(
            question.rejected_evidence(),
            "<output omitted for unexpected question>"
        );

        let mut response = response_with(
            Some(HarnessOutput::Json(serde_json::json!({
                "difficulty":"low",
                "reason":"The cache spans tasks. Test invalidation."
            }))),
            "",
            false,
        );
        response.usage.tool_calls = 1;
        let tool = classify_response(DifficultyContract::Legacy, response).unwrap_err();
        assert_eq!(tool.cause, "unexpected tool use");
        assert!(tool.rejected_evidence().contains("\"difficulty\""));
    }
}
