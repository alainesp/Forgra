use super::*;

pub(super) fn retain_review(
    step: &Step,
    graph: &WorkflowGraph,
    store: &ArtifactStore,
    options: &TaskOptions,
) -> Result<bool> {
    if step.checkpoint_kind() != Some(StepCheckpointKind::ReviewResult)
        || !matches!(
            step.output_type_title(),
            Some("ReviewResultV2" | "ReviewResultV3")
        )
    {
        return Ok(false);
    }
    let Ok(implement) = review_rework_implement_step(graph, step) else {
        return Ok(false);
    };
    Ok(
        options.resolved_step_automation(step) == StepAutomationMode::Manual
            || !automatic_review_rework_budget_available(store, &implement, &step.id)?,
    )
}

pub(super) fn saved_session(
    metadata: &TaskMetadata,
    step: &Step,
    response: &HarnessResponse,
    harness: HarnessKind,
    options: &HarnessOptions,
    cwd: &Utf8Path,
    settings: &GraphExecutionOptions,
) -> Option<ReviewSession> {
    let graph = metadata.graph.as_ref()?;
    let implement = graph.step(&review_rework_implement_step(graph, step).ok()?)?;
    let profile = resolved_step_harness_profile(
        implement,
        &settings.run_options,
        &settings.harness_config,
        &settings.model_catalog,
    );
    let actual = response.actual_invocation.as_ref()?;
    let id = actual
        .thread_id
        .clone()
        .filter(|id| !id.trim().is_empty())?;
    let mut options = options.clone();
    if harness.real_kind() == HarnessKind::Codex {
        if let Some(model) = &actual.model {
            options.model = Some(model.clone());
        }
        if let Some(effort) = &actual.effort {
            options.effort = Some(effort.clone());
        }
        options.codex_service_tier = match actual.service_tier.as_deref() {
            Some("fast" | "priority") => Some(CodexServiceTierOverride::Fast),
            Some("standard" | "default") => Some(CodexServiceTierOverride::Standard),
            _ => options.codex_service_tier,
        };
    }
    Some(ReviewSession {
        execution: metadata.latest_step_execution(&step.id)?.sequence,
        id,
        cwd: cwd.to_owned(),
        harness,
        options,
        implement: Box::new(profile),
    })
}

pub(super) fn implement_label(metadata: &TaskMetadata, review: &str) -> String {
    if let Some(session) = &metadata.review_session
        && metadata
            .latest_step_execution(review)
            .is_some_and(|e| e.sequence == session.execution)
    {
        return format!(
            "{} / {}",
            session.implement.harness.display_name(),
            session
                .implement
                .model
                .as_deref()
                .unwrap_or("default model")
        );
    }
    let invocation = metadata.graph.as_ref().and_then(|graph| {
        let id = review_rework_implement_step(graph, graph.step(review)?).ok()?;
        metadata.step(&id)?.latest_harness_invocation.as_ref()
    });
    invocation.map_or_else(
        || "configured provider / default model".to_owned(),
        |i| {
            format!(
                "{} / {}",
                i.harness.display_name(),
                i.requested_model
                    .as_deref()
                    .or(i.actual_model.as_deref())
                    .unwrap_or("default model")
            )
        },
    )
}

pub(super) fn request_options(
    step: &Step,
    settings: &GraphExecutionOptions,
    edit: Option<&ReviewSessionSubmission>,
) -> (HarnessKind, HarnessOptions) {
    let (harness, current) = resolved_step_harness_options(
        step,
        &settings.run_options,
        &settings.harness_config,
        &settings.model_catalog,
    );
    let Some(edit) = edit else {
        return (harness, current);
    };
    // The repository trust gate only checks Codex profiles. An Antigravity
    // grant cannot authorize a Codex turn, even after a provider override.
    use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode};
    let saved = &edit.session.implement;
    let reviewer = edit.session.harness;
    let codex_grant_required = reviewer.real_kind() == HarnessKind::Codex;
    let grant_valid = !codex_grant_required
        || (saved.harness.real_kind() == HarnessKind::Codex
            && harness.real_kind() == HarnessKind::Codex
            && step
                .harness_profile_role
                .or(step.harness_role)
                .is_none_or(|role| {
                    configured_role_profile(role, &settings.run_options, &settings.harness_config)
                        .harness
                        .real_kind()
                        == HarnessKind::Codex
                }));
    let mut options = edit.session.options.clone();
    options.approval_policy = saved.approval_policy;
    options.codex_sandbox = saved.codex_sandbox;
    if options.full_access_requested() && !(grant_valid && current.full_access_requested()) {
        options.approval_policy = Some(ApprovalPolicy::AskUser);
    }
    if options.codex_sandbox == Some(CodexSandboxMode::DangerFullAccess)
        && !(grant_valid && current.codex_sandbox == saved.codex_sandbox)
    {
        options.codex_sandbox = None;
    }
    (reviewer, options)
}

pub(super) fn attach(
    request: &mut HarnessRequest,
    metadata: &TaskMetadata,
    store: &ArtifactStore,
    edit: &ReviewSessionSubmission,
) -> Result<()> {
    let session = &edit.session;
    anyhow::ensure!(
        request.cwd == session.cwd && request.harness == session.harness,
        "Review session workspace or provider changed"
    );
    let origin = metadata
        .execution(session.execution)
        .filter(|e| e.step_id == edit.review_step)
        .context("missing original Review execution")?;
    let workspace = &mut request.execution.workspace;
    if session.harness.real_kind() == HarnessKind::Antigravity {
        let root = store.root().join(&origin.execution_dir);
        let path = root.join("review-edit.session.json");
        if !path.try_exists()? {
            anyhow::ensure!(
                edit.phase == ReviewSessionPhase::Staged,
                "missing editing session record"
            );
            let original: crate::acp::Session = read_json(root.join("review.session.json"))?;
            crate::artifacts::write_json(&path, &original)?;
        }
        workspace.review_session_file = Some(path);
    }
    let watermark = [&edit.implement_step, &edit.review_step]
        .into_iter()
        .filter_map(|step| metadata.step(step))
        .flat_map(|step| step.request_usage.iter().rev())
        .filter(|r| r.thread_id.as_deref() == Some(&session.id))
        .find_map(|r| r.cumulative_watermark);
    workspace.continuation = Some(SessionContinuation {
        id: session.id.clone(),
        cwd: session.cwd.clone(),
        watermark,
    });
    Ok(())
}

impl TaskRunner {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn prepare_review_session(
        &self,
        staged: &ReviewSessionSubmission,
        metadata: &TaskMetadata,
        store: &ArtifactStore,
        cwd: &Utf8Path,
        root: &Utf8Path,
        settings: &GraphExecutionOptions,
        control: &TaskControl,
    ) -> Result<PreparedSession> {
        let graph = metadata.graph.as_ref().context("missing graph")?;
        let step = graph
            .step(&staged.implement_step)
            .context("missing Implement step")?;
        anyhow::ensure!(
            metadata.review_session.as_ref() == Some(&staged.session)
                && metadata
                    .latest_step_execution(&staged.review_step)
                    .is_some_and(|e| e.sequence == staged.session.execution),
            "Review checkpoint changed"
        );
        let (harness, options) = request_options(step, settings, Some(staged));
        let mut request = HarnessRequest {
            harness,
            harness_role: step.harness_role,
            step_id: step.id.clone(),
            skill: None,
            skill_source: None,
            prompt: String::new(),
            image_attachments: Vec::new(),
            cwd: cwd.to_owned(),
            output_schema: step.output_schema.clone(),
            output_format: step.artifact_format,
            timeout: step.timeout(),
            mode: step.mode,
            permission: step.permission,
            options,
            execution: HarnessExecution::new(
                HarnessExecutionControl::new(control.cancellation_token.clone(), 1),
                Default::default(),
                HarnessExecutionWorkspace::new(
                    settings.codex_process_owner.clone(),
                    Some(root.to_owned()),
                    settings.project_environment.clone(),
                ),
            ),
        };
        attach(&mut request, metadata, store, staged)?;
        tokio::select! {
            _ = control.cancellation_token.cancelled() => bail!("Review session reopening cancelled"),
            result = tokio::time::timeout(Duration::from_secs(45), self.adapters.reopen(&request)) => result.context("Review session reopening timed out")?,
        }
    }
}

pub(crate) fn send_to_implement(
    base: &Utf8Path,
    task_id: Uuid,
    step_id: &str,
    question: Option<&str>,
) -> Result<()> {
    let _lock = ArtifactStore::find_from(base, task_id)?
        .try_acquire_execution_lock()?
        .context("task busy")?;
    let (store, mut metadata, graph, approval, _) =
        load_waiting_approval_step(base, task_id, step_id)?;
    anyhow::ensure!(
        matches!(approval, WaitingCheckpointStep::Failure { .. })
            && metadata.review_edit(step_id).is_some()
            && metadata
                .step(step_id)
                .is_some_and(|s| s.pending_question.as_deref() == question),
        "Review rework checkpoint changed"
    );
    reset_rework_descendants(&store, &mut metadata, &graph, step_id)?;
    store.set_task_status(&mut metadata, TaskStatus::Stopped)
}
