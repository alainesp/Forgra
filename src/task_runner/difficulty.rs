use super::*;
use crate::artifacts::{Difficulty, PlanClassification as Progress};

use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};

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
    let request = TranscriptRequest::Classification { invocation };
    execution.transcripts.push(AuxiliaryTranscript {
        request,
        status: TranscriptStatus::Running,
    });
    store.append_auxiliary_event(
        execution,
        request,
        &TranscriptEvent::agent("Classify plan.md\n"),
    )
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
        Some(Progress::Classified { difficulty, reason }) => {
            format!("\n{difficulty:?} difficulty\n\n{reason}\n")
        }
        _ => format!(
            "\nClassification {}.\n",
            status.notice().unwrap_or("failed")
        ),
    };
    store.append_auxiliary_event(execution, request, &TranscriptEvent::agent(text))?;
    store.write_runtime_metadata_preserving_user_fields(metadata)
}

const PROMPT: &str = "workflow.plan_implement_review.difficulty";
pub(super) use crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION as INVOCATION;

pub(super) fn current(metadata: &TaskMetadata) -> Option<Difficulty> {
    let plan = metadata.step("plan")?;
    let execution = metadata.latest_step_execution("plan")?;
    if execution.attempt != plan.attempts || plan.status != StepStatus::Completed {
        return None;
    }
    match execution.difficulty.as_ref()? {
        Progress::Classified { difficulty, reason } if valid_reason(reason.trim()) => {
            Some(*difficulty)
        }
        _ => None,
    }
}

pub(super) fn enabled(metadata: &TaskMetadata, step: &Step) -> bool {
    metadata.workflow_id == crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
        && step.id == "plan"
        && step.harness_role == Some(HarnessRole::WorkflowPlan)
        && metadata
            .prompt_snapshot
            .as_ref()
            .is_some_and(|s| s.templates.contains_key(PROMPT))
}

pub(super) fn recoverable(
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    step: &Step,
) -> Result<bool> {
    let Some(plan) = metadata.step(&step.id) else {
        return Ok(false);
    };
    if !matches!(
        plan.status,
        StepStatus::Running | StepStatus::Blocked | StepStatus::Failed
    ) {
        return Ok(false);
    }
    let violation = read_only_worktree_violation_file_name(plan.attempts);
    if plan
        .auxiliary_artifacts
        .iter()
        .any(|a| a.label == violation)
    {
        return Ok(false);
    }
    if plan.status == StepStatus::Blocked
        && metadata
            .latest_step_execution("plan")
            .is_none_or(|execution| execution.difficulty.is_none())
    {
        return Ok(false);
    }
    // An atomic plan write can precede the metadata update by one crash.
    Ok(metadata
        .latest_step_execution("plan")
        .is_some_and(|e| e.attempt == plan.attempts)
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

fn schema() -> serde_json::Value {
    serde_json::json!({
        "title":"PlanDifficulty","type":"object","additionalProperties":false,
        "properties":{
            "difficulty":{"type":"string","enum":["high","medium","low"]},
            "reason":{"type":"string","minLength":1}
        },
        "required":["difficulty","reason"]
    })
}

fn parse(value: &serde_json::Value) -> Result<Progress> {
    validate_json(value, &schema())?;
    let difficulty: Difficulty = serde_json::from_value(value["difficulty"].clone())?;
    let reason = value["reason"].as_str().unwrap_or_default().trim();
    if !valid_reason(reason) {
        bail!("expected two or three sentences");
    }
    Ok(Progress::Classified {
        difficulty,
        reason: reason.to_owned(),
    })
}

fn valid_reason(reason: &str) -> bool {
    let sentences = reason
        .split_whitespace()
        .filter(|word| {
            word.trim_end_matches(['"', ')', '”'])
                .ends_with(['.', '!', '?'])
                && word.chars().any(char::is_alphanumeric)
        })
        .count();
    (2..=3).contains(&sentences)
        && reason
            .trim_end_matches(['"', ')', '”'])
            .ends_with(['.', '!', '?'])
}

// Only provider failures are advisory. Keep errors from the audit, transcript
// and metadata stores on the normal failure path.
#[derive(Debug, thiserror::Error)]
#[error("{0:#}")]
pub(super) struct ProviderError(pub anyhow::Error);

fn classify_response(response: HarnessResponse) -> Result<Progress> {
    if response.user_question.is_some() {
        bail!("unexpected question");
    }
    if response.usage.tool_calls != 0 {
        bail!("unexpected tool use");
    }
    parse(response.output.context("missing output")?.as_json()?)
}

impl TaskRunner {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_classified_plan(
        &self,
        step: &Step,
        graph: &WorkflowGraph,
        store: &ArtifactStore,
        metadata: &mut TaskMetadata,
        worktree: &Utf8Path,
        control: &TaskControl,
        options: &GraphExecutionOptions,
        automatic_review_reworks: &mut u32,
        harness: HarnessKind,
        mut profile: HarnessOptions,
    ) -> Result<StepDisposition> {
        let plan = store.read_markdown_artifact("plan")?;
        let execution = metadata
            .latest_step_execution("plan")
            .context("missing Plan execution")?;
        let attempt = execution.attempt;
        let artifact = store
            .latest_execution("plan")?
            .output_path(StepArtifactFormat::Markdown)
            .strip_prefix(store.root())?
            .as_str()
            .replace('\\', "/");
        let progress = execution.difficulty.clone().unwrap_or(Progress::Pending);
        let result = match progress {
            Progress::Classified { .. } | Progress::Skipped { .. } => progress,
            Progress::Submitted => {
                finish_transcript(
                    store,
                    metadata,
                    &mut Default::default(),
                    TranscriptStatus::Interrupted,
                    None,
                )?;
                Progress::Skipped {
                    warning: "Difficulty unavailable because submission was interrupted.".into(),
                }
            }
            Progress::Pending => {
                if control.cancellation_token.is_cancelled() {
                    bail!("cancelled before difficulty classification");
                }
                let prompt = PromptCatalog::load_for_target(&metadata.target)?.render(
                    PROMPT,
                    metadata.prompt_snapshot.as_deref(),
                    &PromptValues::new().with("plan", &plan),
                )?;
                if harness.real_kind() == HarnessKind::Codex {
                    profile.effort =
                        Some(profile.codex_effort_for_role(step.harness_role).to_owned());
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
                execution.idle_recovery.policy.max_recoveries = 0;
                let request = HarnessRequest {
                    harness,
                    harness_role: None,
                    step_id: INVOCATION.into(),
                    skill: None,
                    skill_source: None,
                    image_attachments: Vec::new(),
                    prompt,
                    cwd: cwd.to_owned(),
                    output_schema: schema(),
                    output_format: StepArtifactFormat::Json,
                    timeout: step.timeout(),
                    mode: StepMode::ReadOnly,
                    permission: PermissionPosture::ReadOnly,
                    options: profile,
                    execution,
                };
                let mut capture = TranscriptStreamCapture::default();
                let guard = read_only_worktree_snapshot(step, worktree)?;
                let response = self
                    .execute_audited_harness_request(
                        request,
                        store,
                        metadata,
                        "plan",
                        "plan",
                        attempt,
                        control,
                        &mut capture,
                    )
                    .await;
                if let Some(disposition) = handle_harness_read_only_guard(
                    &guard,
                    step,
                    store,
                    metadata,
                    control,
                    attempt,
                    "Plan difficulty",
                    &capture,
                )? {
                    finish_transcript(
                        store,
                        metadata,
                        &mut capture,
                        TranscriptStatus::Failed,
                        None,
                    )?;
                    // A safety violation requires a fresh execution.
                    metadata
                        .step_executions
                        .iter_mut()
                        .rev()
                        .find(|e| e.step_id == "plan")
                        .context("missing Plan execution")?
                        .difficulty = None;
                    store.write_runtime_metadata_preserving_user_fields(metadata)?;
                    return Ok(disposition);
                }
                if control.cancellation_token.is_cancelled() {
                    finish_transcript(
                        store,
                        metadata,
                        &mut capture,
                        TranscriptStatus::Cancelled,
                        None,
                    )?;
                    bail!("cancelled during difficulty classification");
                }
                let timed_out = response.as_ref().is_err_and(|error| {
                    let text = format!("{error:#}").to_lowercase();
                    text.contains("timed out") || text.contains("timeout")
                });
                let result = match response {
                    Ok(response) => classify_response(response).unwrap_or_else(|_| Progress::Skipped {
                        warning: "Difficulty unavailable because the classifier returned an invalid response.".into(),
                    }),
                    Err(error) if error.is::<ProviderError>() && !is_user_abort_error(&error.to_string()) => Progress::Skipped {
                        warning: "Difficulty unavailable because the classifier request failed.".into(),
                    },
                    Err(error) => {
                        finish_transcript(store, metadata, &mut capture, TranscriptStatus::Failed, None)?;
                        return Err(error);
                    }
                };
                let status = if matches!(result, Progress::Classified { .. }) {
                    TranscriptStatus::Completed
                } else if timed_out {
                    TranscriptStatus::TimedOut
                } else {
                    TranscriptStatus::Failed
                };
                finish_transcript(store, metadata, &mut capture, status, Some(&result))?;
                result
            }
        };
        if let Progress::Skipped { warning } = &result {
            let warnings = &mut metadata.step_mut("plan")?.warnings;
            if !warnings.contains(warning) {
                warnings.push(warning.clone());
            }
        }
        set_progress(metadata, result)?;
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
        store.write_runtime_metadata_preserving_user_fields(metadata)?;
        let output = HarnessOutput::Markdown(plan);
        metadata.update_step("plan", |step| step.mark_completed(artifact))?;
        update_completed_step_task_title(metadata, step, &output);
        // Manual completion is published together with the approval question.
        if options.run_options.resolved_step_automation(step) == StepAutomationMode::Automatic {
            store.write_runtime_metadata_preserving_user_fields(metadata)?;
        }
        handle_completed_step(
            step,
            graph,
            store,
            metadata,
            &output,
            &options.run_options,
            automatic_review_reworks,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn difficulty_schema_and_sentence_count() {
        for rating in ["high", "medium", "low"] {
            assert!(parse(&serde_json::json!({"difficulty":rating,"reason":"The cache spans tasks. Test invalidation."})).is_ok());
        }
        for reason in ["", "  ", "One.", "One. Two. Three. Four."] {
            assert!(parse(&serde_json::json!({"difficulty":"low","reason":reason})).is_err());
        }
        assert!(parse(&serde_json::json!({"difficulty":"other","reason":"One. Two."})).is_err());
    }
}
