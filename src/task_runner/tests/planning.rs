use super::*;

#[test]
fn completing_workflow_plan_markdown_persists_clean_task_title() {
    let (_temp, root) = temp_utf8_dir();
    let step = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let mut metadata = TaskMetadata::new("single", root.clone(), None, TaskKind::Workflow, 1);
    metadata.title = "Original prompt title".to_owned();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let markdown = "# **Implementation** _Plan_\n\n- keep raw artifact markdown";

    complete_step(
        &store,
        &mut metadata,
        &step,
        &HarnessOutput::Markdown(markdown.to_owned()),
    )
    .unwrap();

    assert_eq!(metadata.title, "Implementation Plan");
    assert_eq!(store.read_metadata().unwrap().title, "Implementation Plan");
    assert_eq!(store.read_markdown_artifact("plan").unwrap(), markdown);
}

#[test]
fn workflow_image_attachments_are_retained_in_task_root_and_resolved_for_requests() {
    let (_temp, root) = temp_utf8_dir();
    let source_dir = forgra_root(&root)
        .join("tmp")
        .join("composer-attachments")
        .join(Uuid::new_v4().to_string());
    fs::create_dir_all(&source_dir).unwrap();
    let source = source_dir.join("source.png");
    fs::write(&source, b"png-bytes").unwrap();
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "inspect".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: vec![HarnessImageAttachment {
                name: "source.png".to_owned(),
                path: source.clone(),
                mime_type: "image/png".to_owned(),
                width: 10,
                height: 12,
                size_bytes: 9,
            }],
        }),
        TaskKind::Workflow,
        1,
    );
    let store = ArtifactStore::create(&root, &metadata).unwrap();

    retain_workflow_input_image_attachments(&store, &mut metadata).unwrap();

    let retained = &metadata.input.as_ref().unwrap().image_attachments[0];
    assert_eq!(retained.path.as_str(), "attachments/image-01.png");
    let retained_path = store.attachments_dir().join("image-01.png");
    assert_eq!(fs::read(&retained_path).unwrap(), b"png-bytes");

    let request_attachments = workflow_image_attachments_for_request(&store, &metadata).unwrap();
    assert_eq!(request_attachments.len(), 1);
    assert_eq!(request_attachments[0].path, retained_path);

    let persisted = store.read_metadata().unwrap();
    assert_eq!(
        persisted.input.unwrap().image_attachments[0].path.as_str(),
        "attachments/image-01.png"
    );
}

#[test]
fn harness_invocation_audit_records_image_attachment_metadata() {
    let (_temp, root) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let step = read_only_step::<GateResult>("implement", HarnessKind::FakeAntigravity, Vec::new())
        .unwrap();
    metadata.steps.push(StepTaskMetadata::pending(&step));
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let attachment = HarnessImageAttachment {
        name: "image-1.png".to_owned(),
        path: root.join("attachments/image-01.png"),
        mime_type: "image/png".to_owned(),
        width: 2,
        height: 1,
        size_bytes: 75,
    };
    let request = HarnessRequest {
        harness: HarnessKind::FakeAntigravity,
        harness_role: Some(HarnessRole::WorkflowImplement),
        step_id: "implement".to_owned(),
        skill: None,
        skill_source: None,
        prompt: "inspect".to_owned(),
        image_attachments: vec![attachment.clone()],
        cwd: root.clone(),
        output_schema: json!({}),
        output_format: StepArtifactFormat::Json,
        timeout: TEST_STEP_TIMEOUT,
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: HarnessOptions::default(),
        execution: HarnessExecution::default(),
    };

    let index =
        begin_harness_invocation_audit(&store, &mut metadata, "implement", &request).unwrap();

    assert_eq!(index, 1);
    let invocations = store.read_harness_invocations("implement").unwrap();
    assert_eq!(invocations.len(), 1);
    assert_eq!(invocations[0].image_attachments, vec![attachment]);
}

#[test]
fn prepare_subtask_group_rejects_child_target_mismatch() {
    let (_temp, target) = temp_git_repo();
    let (_other_temp, other_target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::new());
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);

    let error = runner
        .prepare_subtask_group(
            "parent task",
            target.clone(),
            vec![SubtaskSpec::new(
                "other child",
                "readonly",
                workflow_input(&other_target, "other"),
            )],
        )
        .unwrap_err();

    assert!(format!("{error:#}").contains("not parent target"));
}

#[test]
fn audit_module_validation_rejects_missing_and_duplicate_paths_and_names() {
    let (_temp, target) = temp_git_repo();
    let context = WorkflowOutputSemanticContext {
        task_worktree: Some(&target),
        input: None,
    };
    for (modules, reason) in [
        (
            vec![audit_codebase_module_value("core", vec!["absent"])],
            "untracked path",
        ),
        (
            vec![audit_codebase_module_value(
                "core",
                vec!["README.md", "README.md/"],
            )],
            "duplicate path",
        ),
        (
            vec![
                audit_codebase_module_value("Core", vec!["README.md"]),
                audit_codebase_module_value(" core ", vec!["README.md"]),
            ],
            "duplicate module name",
        ),
    ] {
        let error = validate_audit_codebase_modules_semantics(
            &audit_codebase_modules_value(modules),
            &context,
        )
        .unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
}

#[test]
fn audit_summary_validation_rejects_blank_finding_fields() {
    for field in ["title", "evidence", "fix_prompt"] {
        let mut finding =
            audit_codebase_finding_value("Repair queue", "high", "Queue", "Repair the queue.");
        finding[field] = json!("  ");
        let error = validate_audit_codebase_summary_semantics(
            &audit_codebase_summary_value(vec![finding]),
            &WorkflowOutputSemanticContext::empty(),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains(&format!("blank {field}")),
            "{error}"
        );
    }
}

#[test]
fn catalog_default_does_not_replace_runtime_derived_audit_module_limit() {
    let (_temp, target) = temp_git_repo();
    let input = WorkflowInput {
        user_prompt: "focus queue delivery".to_owned(),
        target: target.clone(),
        input: Some(serde_json::json!({
            "audit_codebase": {"max_modules": 7}
        })),
        image_attachments: Vec::new(),
    };
    let workflow = crate::workflows::built_in_workflows()
        .into_iter()
        .find(|workflow| workflow.id() == "__audit_codebase_modules")
        .unwrap();
    let graph = workflow.graph(&input).unwrap();
    let step = graph.step("audit_codebase_modules").unwrap();
    let metadata = TaskMetadata::new(
        workflow.id(),
        target.clone(),
        Some(input),
        TaskKind::Workflow,
        1,
    );
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    let prompt = catalog_step_prompt(step, &graph, &store, true).unwrap();
    assert!(prompt.contains("\"max_modules\": 7"));
    assert!(!prompt.contains("\"max_modules\": 2"));
}

#[test]
fn plan_subtasks_approval_provenance_json_compatibility() -> Result<()> {
    let manual = crate::artifacts::PlanGroup {
        sequence: 1,
        attempt: 1,
        question: Some("executions/1/question-01.json".to_owned()),
        markdown_digest: "m".to_owned(),
        review_override: None,
        assessment_digest: "a".to_owned(),
        outcomes: vec!["one".to_owned(), "two".to_owned()],
        generation: 1,
        prepared: 0,
        phase: crate::artifacts::GroupPhase::Preparing,
        pause: None,
        answer_order: Some(7),
        serial_predecessors: vec![],
        results: vec![],
        superseded: vec![],
        retry_input: None,
        integration: None,
        instructions: "i".to_owned(),
    };
    let mut value = serde_json::to_value(&manual)?;
    assert_eq!(value["question"], "executions/1/question-01.json");
    assert_eq!(value["answer_order"], 7);
    // Historical manual JSON may omit the optional answer ordering.
    value.as_object_mut().unwrap().remove("answer_order");
    let restored: crate::artifacts::PlanGroup = serde_json::from_value(value.clone())?;
    assert_eq!(
        restored.question.as_deref(),
        Some("executions/1/question-01.json")
    );
    assert!(restored.answer_order.is_none());
    // Strict deserialization is preserved.
    let mut strict = value;
    strict["bogus"] = json!(true);
    assert!(serde_json::from_value::<crate::artifacts::PlanGroup>(strict).is_err());
    // Automatic JSON omits both approval-provenance fields.
    let automatic = crate::artifacts::PlanGroup {
        question: None,
        answer_order: None,
        ..manual.clone()
    };
    let value = serde_json::to_value(&automatic)?;
    assert!(value.get("question").is_none());
    assert!(value.get("answer_order").is_none());
    let reloaded: crate::artifacts::PlanGroup = serde_json::from_value(value)?;
    assert!(reloaded.question.is_none() && reloaded.answer_order.is_none());
    Ok(())
}

#[test]
fn diagram_attempt_cross_repository_ownership_and_inheritance() -> Result<()> {
    let (_workspace, workspace) = temp_git_repo();
    let (_target, target) = temp_git_repo();
    let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    for (base, model) in [(&workspace, "workspace/model"), (&target, "target/model")] {
        fs::create_dir_all(base.join(".forgra"))?;
        fs::write(
            base.join(".forgra/tui.json"),
            json!({"workflow_overrides":{
                "plan_implement_review":{
                    "git":{"harness":"opencode","model":model},
                    "implement":{"harness":"opencode","model":model,"role_selection":"manual"}
                }
            }})
            .to_string(),
        )?;
    }
    let settings = load_graph_execution_settings(&target, &workspace)?;
    let options = TaskOptions::default()
        .diagram()
        .with_step_automation_overrides([("git".into(), StepAutomationMode::Manual)]);
    let view = options.with_diagram(workflow, Some(&settings.diagram));
    assert_eq!(
        view.harness_override_for_step("git")
            .unwrap()
            .model
            .as_deref(),
        Some("workspace/model")
    );
    let backlog = options
        .clone()
        .without_composer_role_selections(workflow)
        .with_diagram(workflow, Some(&settings.diagram));
    assert!(backlog.harness_override_for_step("implement").is_none());
    assert_eq!(
        backlog.harness_override_for_step("git"),
        view.harness_override_for_step("git")
    );
    assert_eq!(
        TaskOptions::default().with_diagram(workflow, Some(&settings.diagram)),
        TaskOptions::default()
    );
    fs::write(workspace.join(".forgra/tui.json"), "{}")?;
    assert_eq!(view.effective(&workspace, workflow)?, options);
    fs::write(workspace.join(".forgra/tui.json"), "{")?;
    assert!(load_graph_execution_settings(&target, &workspace).is_err());
    Ok(())
}

#[test]
fn planning_automation_decision_precedence_and_rework_mapping() {
    use StepAutomationMode::{Automatic, Manual};
    let graph = crate::workflows::built_in_registry()
        .unwrap()
        .require("plan_implement_review")
        .unwrap()
        .graph(&WorkflowInput {
            user_prompt: "request".to_owned(),
            target: camino::Utf8PathBuf::from("."),
            input: None,
            image_attachments: Vec::new(),
        })
        .unwrap();
    let plan = graph.step("plan").unwrap();
    let replan = graph.step("replan").unwrap();
    let options = TaskOptions::default().with_step_automation_overrides([
        ("plan".to_owned(), Manual),
        ("replan".to_owned(), Manual),
        ("implement".to_owned(), Manual),
    ]);
    let decisions = |control: &TaskControl, options: &TaskOptions| {
        [plan, replan].map(|step| {
            control
                .decision("plan_implement_review", step, options)
                .automation
        })
    };
    let control = live_control(&[("replan", Automatic), ("implement", Automatic)]);
    assert_eq!(decisions(&control, &options), [Manual, Automatic]);

    let auto_options = TaskOptions::default().with_step_automation_overrides([
        ("plan".to_owned(), Automatic),
        ("replan".to_owned(), Automatic),
    ]);
    let live_manual = live_control(&[("replan", Manual)]);
    assert_eq!(decisions(&live_manual, &auto_options), [Automatic, Manual]);
    let plan_only = live_control(&[("plan", Automatic)]);
    assert_eq!(
        decisions(&plan_only, &TaskOptions::default()),
        [Automatic, Manual]
    );

    for plan_mode in [Manual, Automatic] {
        for replan_mode in [Manual, Automatic] {
            let live = live_control(&[("plan", plan_mode), ("replan", replan_mode)]);
            for saved in [&options, &auto_options] {
                assert_eq!(decisions(&live, saved), [plan_mode, replan_mode]);
                for (forced, expected) in [
                    (TaskAutomationMode::Manual, Manual),
                    (TaskAutomationMode::Automatic, Automatic),
                ] {
                    let forced_options = saved.clone().with_automation(forced);
                    assert_eq!(decisions(&live, &forced_options), [expected; 2]);
                    for step in ["plan", "replan"] {
                        assert_eq!(
                            forced_options.step_automation_override(step),
                            saved.step_automation_override(step)
                        );
                    }
                }
            }
        }
    }

    let rework = Step::harness::<ImplementationResult>(
        "rework-1",
        HarnessKind::FakeCodex,
        "test",
        vec!["plan".to_owned()],
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap()
    .with_automation(Manual);
    assert_eq!(rework.id, "rework-1");
    assert_eq!(
        control
            .decision("plan_implement_review", &rework, &options)
            .automation,
        Automatic
    );
    assert_eq!(options.resolved_step_automation(&rework), Manual);
}

#[tokio::test]
async fn fresh_plan_auto_only_launch_manifest_contains_replan_manual() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let options = TaskOptions::default()
        .with_labels(["keep".to_owned()])
        .with_step_automation_overrides([
            ("plan".to_owned(), StepAutomationMode::Automatic),
            ("review".to_owned(), StepAutomationMode::Manual),
        ]);
    let original = options.clone();
    let (outcome, manifest) = crate::launch_manifest::prepare_triggered_workflow_launch(
        &target,
        "plan_implement_review",
        workflow_input(&target, "request"),
        1,
        options,
    )?;
    assert_eq!(original.step_automation_override("replan"), None);
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let saved = store
        .read_metadata()?
        .runtime_options
        .expect("persisted options");
    assert_eq!(
        saved.step_automation_override("replan"),
        Some(StepAutomationMode::Manual)
    );
    assert_eq!(
        saved.step_automation_override("review"),
        Some(StepAutomationMode::Manual)
    );
    assert_eq!(saved.labels(), ["keep".to_owned()]);
    assert_eq!(
        manifest
            .workflow_options()
            .unwrap()
            .step_automation_override("replan"),
        Some(StepAutomationMode::Manual)
    );
    let persisted = crate::launch_manifest::read_tui_launch_manifest(&outcome.task_dir)?;
    assert_eq!(
        persisted
            .workflow_options()
            .unwrap()
            .step_automation_override("replan"),
        Some(StepAutomationMode::Manual)
    );
    let workspace_config = target.join(".forgra/tui.json");
    if workspace_config.exists() {
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&workspace_config)?)?;
        let replan = value
            .get("workflow_overrides")
            .and_then(|overrides| overrides.get("plan_implement_review"))
            .and_then(|steps| steps.get("replan"));
        assert!(
            replan.is_none(),
            "workspace config gained a Replan override"
        );
    }
    Ok(())
}

#[test]
fn classification_disabled_profiles_and_forecast_narrow_to_fallback() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let settings = load_graph_execution_settings(&target, &target)?;
    let graph = crate::workflows::built_in_registry()?
        .require("plan_implement_review")?
        .graph(&workflow_input(&target, "request"))?;
    let mut options = TaskOptions::default();
    options.plan_classification_enabled = false;
    let implement = graph.step("implement").unwrap();
    let review = graph.step("review").unwrap();
    let profiles = |step: &Step| {
        possible_step_profiles(
            None,
            step,
            &options,
            &settings.harness_config,
            &settings.model_catalog,
        )
    };
    let implement_profiles = profiles(implement);
    assert_eq!(implement_profiles.len(), 1);
    assert_eq!(implement_profiles[0].0, Some(HarnessRole::ImplementXHigh));
    let review_profiles = profiles(review);
    assert_eq!(review_profiles.len(), 1);
    assert_eq!(review_profiles[0].0, Some(HarnessRole::ReviewXHigh));

    // Explicit Manual overrides remain reachable.
    let manual = options.clone().with_step_harness_override(
        "implement".into(),
        StepHarnessOverride {
            role_selection: Some(crate::task_options::RoleSelection::Manual),
            ..Default::default()
        },
    );
    let manual_profiles = possible_step_profiles(
        None,
        implement,
        &manual,
        &settings.harness_config,
        &settings.model_catalog,
    );
    assert_eq!(manual_profiles.len(), 1);
    assert_eq!(
        manual_profiles[0].0,
        Some(HarnessRole::WorkflowImplement.manual_profile())
    );
    Ok(())
}

#[test]
fn classification_disabled_image_preflight_ignores_unreachable_tiers() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let graph = crate::workflows::built_in_registry()?
        .require("plan_implement_review")?
        .graph(&workflow_input(&target, "request"))?;
    let config = crate::harness_config::parse_forgra_config(
        r#"{"harness_profiles":{"text":{"harness":"codex","model":"p/text"}},
            "roles":{"implement_low":"text"}}"#,
    )?;
    let catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            crate::harness_catalog::parse_codex_debug_models(
                r#"{"id":"p/text","modalities":{"input":["text"]}}"#,
            )?,
        )]),
    };
    let enabled = validate_image_profiles(None, &graph, &TaskOptions::default(), &config, &catalog)
        .expect_err("the reachable 1–3 profile rejects images");
    assert!(enabled.to_string().contains("implement_low"), "{enabled:#}");
    let mut disabled = TaskOptions::default();
    disabled.plan_classification_enabled = false;
    validate_image_profiles(None, &graph, &disabled, &config, &catalog)?;
    Ok(())
}

async fn run_disabled_classification_workflow(
    replan: crate::harness_config::RefactorMinimum,
    refactor: crate::harness_config::RefactorMinimum,
) -> Result<(TaskMetadata, Arc<FakeHarnessAdapter>)> {
    use crate::harness_config::{
        RefactorMinimum, update_classification_enabled, update_refactor_minimum,
        update_replan_minimum, update_subtasks_minimum,
    };
    let (_temp, target) = temp_git_repo();
    update_classification_enabled(&target, false)?;
    update_replan_minimum(&target, replan)?;
    update_refactor_minimum(&target, refactor)?;
    update_subtasks_minimum(&target, RefactorMinimum::Low)?;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("Original plan".into())],
        ),
        (
            "plan_labeling".into(),
            vec![FakeAction::json(json!({"labels": []}))],
        ),
        (
            "replan".into(),
            vec![FakeAction::text("Revised plan".into())],
        ),
        (
            "implement".into(),
            vec![implementation_edit("new.txt", "added")],
        ),
        (
            "refactor".into(),
            vec![implementation_edit("refined.txt", "improved")],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Add feature"))],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone());
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskControl::default(),
            TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
        )
        .await?;
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    Ok((store.read_metadata()?, fake))
}

#[tokio::test]
async fn classification_disabled_imported_plan_skips_classifier_and_finalizes() -> Result<()> {
    use crate::harness_config::{
        RefactorMinimum, update_classification_enabled, update_refactor_minimum,
    };
    let (_temp, target) = temp_git_repo();
    update_classification_enabled(&target, false)?;
    update_refactor_minimum(&target, RefactorMinimum::Disabled)?;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan_labeling".into(),
            vec![FakeAction::json(json!({"labels": ["feature"]}))],
        ),
        (
            "implement".into(),
            vec![implementation_edit("new.txt", "added")],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Add feature"))],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone());
    let transcript = crate::artifacts::encode_transcript_event(
        &crate::artifacts::TranscriptEvent::agent("Imported plan"),
    )?;
    let import = InteractivePlan {
        plan: "## Imported plan\n- implement it".into(),
        transcript,
        source: json!({}),
        attachments: Vec::new(),
    };
    let id = runner.prepare_interactive_plan(
        &target,
        workflow_input(&target, "implement imported plan"),
        TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
        import,
    )?;
    let store = ArtifactStore::open(&target, id)?;
    let metadata = store.read_metadata()?;
    assert!(
        !metadata
            .runtime_options
            .as_ref()
            .unwrap()
            .plan_classification_enabled
    );
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert!(execution.interactive_import);
    assert!(
        execution.difficulty.is_none(),
        "imported Plan must not schedule classification when disabled"
    );
    assert_eq!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Pending),
        "imported Plan schedules labeling independently of classification"
    );
    let outcome = runner
        .start_prepared(&target, id, TaskControl::default())
        .await?;
    assert_eq!(
        outcome.status,
        TaskStatus::Completed,
        "calls={:?} metadata={:?}",
        fake.calls(),
        store.read_metadata()?
    );
    let requests = fake.requests();
    assert!(
        requests.iter().all(
            |request| request.harness_role != Some(HarnessRole::Classification)
                && request.step_id != "plan"
        ),
        "imported Plan and classifier must not run: {requests:?}"
    );
    let implement = requests
        .iter()
        .find(|request| request.step_id == "implement")
        .expect("implement request");
    assert_eq!(implement.harness_role, Some(HarnessRole::ImplementXHigh));
    let review = requests
        .iter()
        .find(|request| request.step_id == "review")
        .expect("review request");
    assert_eq!(review.harness_role, Some(HarnessRole::ReviewXHigh));
    let metadata = store.read_metadata()?;
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Completed);
    assert!(
        metadata
            .latest_step_execution("plan")
            .unwrap()
            .difficulty
            .is_none()
    );
    assert_eq!(metadata.labels, vec!["feature".to_owned()]);
    Ok(())
}

#[tokio::test]
async fn classification_disabled_runs_fallback_roles_and_replan_refactor() -> Result<()> {
    let (metadata, fake) = run_disabled_classification_workflow(
        crate::harness_config::RefactorMinimum::High,
        crate::harness_config::RefactorMinimum::High,
    )
    .await?;
    let requests = fake.requests();
    assert!(
        requests
            .iter()
            .all(|request| request.harness_role != Some(HarnessRole::Classification)),
        "classifier must not be requested: {requests:?}"
    );
    assert!(!fake.calls().iter().any(|call| call == "plan_difficulty"));
    let implement = requests
        .iter()
        .find(|request| request.step_id == "implement")
        .expect("implement request");
    assert_eq!(implement.harness_role, Some(HarnessRole::ImplementXHigh));
    let review = requests
        .iter()
        .find(|request| request.step_id == "review")
        .expect("review request");
    assert_eq!(review.harness_role, Some(HarnessRole::ReviewXHigh));
    assert!(
        requests.iter().any(|request| request.step_id == "replan"
            && request.harness_role == Some(HarnessRole::Replan)),
        "Replan runs via the 9–10 fallback"
    );
    assert!(
        requests.iter().any(|request| request.step_id == "refactor"
            && request.harness_role == Some(HarnessRole::Refactor)),
        "Refactor runs via the 9–10 fallback"
    );

    let plan = metadata
        .latest_step_execution("plan")
        .expect("plan execution");
    assert!(plan.difficulty.is_none());
    assert!(
        plan.transcripts.iter().all(|t| matches!(
            t.request,
            crate::artifacts::TranscriptRequest::Labeling { .. }
        )),
        "no classification transcript; labeling runs independently: {:?}",
        plan.transcripts
    );
    assert!(
        requests
            .iter()
            .any(|request| request.step_id == "plan_labeling"
                && request.harness_role == Some(HarnessRole::Labeling)),
        "labeling runs while classification is disabled: {requests:?}"
    );
    assert_eq!(
        plan.labeling,
        Some(crate::artifacts::PlanLabeling::Labeled { labels: Vec::new() })
    );
    assert!(metadata.step("plan").unwrap().warnings.is_empty());
    let forecast = &plan.forecast;
    let implement_row = forecast
        .iter()
        .find(|row| row.step == "implement")
        .expect("implement forecast");
    assert_eq!(implement_row.role, Some(HarnessRole::ImplementXHigh));
    assert_eq!(implement_row.difficulty, None);
    assert!(!implement_row.manual);
    let review_row = forecast
        .iter()
        .find(|row| row.step == "review")
        .expect("review forecast");
    assert_eq!(review_row.role, Some(HarnessRole::ReviewXHigh));
    assert_eq!(review_row.difficulty, None);
    assert!(metadata.step("replan").is_some());
    assert_eq!(
        metadata.step("replan").unwrap().status,
        StepStatus::Completed
    );
    assert!(metadata.step("refactor").is_some());
    assert_eq!(
        metadata.step("refactor").unwrap().status,
        StepStatus::Completed
    );
    assert!(
        metadata.automatic_split_recovery().is_none()
            && metadata.plan_group().is_none()
            && metadata.subtasks.is_none(),
        "auto-subtasks must not trigger without a Scored assessment"
    );
    Ok(())
}

#[tokio::test]
async fn classification_disabled_skips_disabled_replan_and_refactor() -> Result<()> {
    use crate::harness_config::RefactorMinimum;
    let (metadata, fake) =
        run_disabled_classification_workflow(RefactorMinimum::Disabled, RefactorMinimum::Disabled)
            .await?;
    assert!(!fake.calls().iter().any(|call| call == "replan"));
    assert!(!fake.calls().iter().any(|call| call == "refactor"));
    assert!(metadata.step("replan").is_none());
    assert!(metadata.step("refactor").is_none());
    let requests = fake.requests();
    let implement = requests
        .iter()
        .find(|request| request.step_id == "implement")
        .expect("implement request");
    assert_eq!(implement.harness_role, Some(HarnessRole::ImplementXHigh));
    let review = requests
        .iter()
        .find(|request| request.step_id == "review")
        .expect("review request");
    assert_eq!(review.harness_role, Some(HarnessRole::ReviewXHigh));
    Ok(())
}

fn planning_fake(tier: &str, replan_actions: Vec<FakeAction>) -> Arc<FakeHarnessAdapter> {
    Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("Original plan".into())],
        ),
        (
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response(
                tier,
                "Edit a file. Verify it.",
            ))],
        ),
        ("replan".into(), replan_actions),
        (
            "implement".into(),
            vec![implementation_edit("new.txt", "added")],
        ),
    ]))
}

fn remove_saved_replan_override(options: &TaskOptions) -> TaskOptions {
    let mut value = serde_json::to_value(options).unwrap();
    if let Some(overrides) = value
        .get_mut("step_automation_overrides")
        .and_then(serde_json::Value::as_object_mut)
    {
        overrides.remove("replan");
    }
    serde_json::from_value(value).unwrap()
}

fn prepare_legacy_planning_task(
    runner: &TaskRunner,
    target: &Utf8Path,
    prepared_options: TaskOptions,
    strip_replan: bool,
) -> Result<Uuid> {
    let id = runner
        .prepare_start_with_options(
            "plan_implement_review",
            workflow_input(target, "request"),
            1,
            prepared_options,
        )?
        .task_id;
    if strip_replan {
        let store = ArtifactStore::open(target, id)?;
        let mut metadata = store.read_metadata()?;
        metadata.runtime_options = Some(remove_saved_replan_override(
            metadata.runtime_options.as_ref().unwrap(),
        ));
        store.replace_metadata(&metadata)?;
    }
    Ok(id)
}

#[test]
fn legacy_snapshot_publication_is_idempotent_and_preserves_user_fields() -> Result<()> {
    use StepAutomationMode::Automatic;
    let (_temp, target) = temp_git_repo();
    let fake = planning_fake("high", vec![FakeAction::text("Revised plan".into())]);
    let runner = fake_builtin_runner(fake);
    let id = prepare_legacy_planning_task(
        &runner,
        &target,
        TaskOptions::default().with_step_automation_overrides([("plan".to_owned(), Automatic)]),
        true,
    )?;
    let store = ArtifactStore::open(&target, id)?;
    let mut metadata = store.read_metadata()?;
    let normalized = restore_task_options(&metadata);
    assert_eq!(
        normalized.step_automation_override("replan"),
        Some(Automatic)
    );
    persist_runtime_options_snapshot(&store, &mut metadata, &normalized)?;
    assert_eq!(
        store
            .read_metadata()?
            .runtime_options
            .as_ref()
            .unwrap()
            .step_automation_override("replan"),
        Some(Automatic)
    );

    store.update_labels(|labels| {
        labels.push("user-label".to_owned());
        Ok(())
    })?;
    store.set_favorite(true)?;

    // A stale in-memory record republishing the identical snapshot must not
    // write at all, and a changed snapshot must keep the intervening
    // label and favorite updates.
    let metadata_path = store.metadata_path();
    {
        let _fault = set_before_persist_fault_hook(move |path| {
            if path == metadata_path.as_std_path() {
                anyhow::bail!("identical snapshot must not persist");
            }
            Ok(())
        });
        let mut stale = metadata.clone();
        persist_runtime_options_snapshot(&store, &mut stale, &normalized)?;
    }
    let changed = normalized.clone().with_labels(["stale".to_owned()]);
    let mut stale = metadata.clone();
    persist_runtime_options_snapshot(&store, &mut stale, &changed)?;
    let saved = store.read_metadata()?;
    assert!(
        saved.labels.contains(&"user-label".to_owned()),
        "{:?}",
        saved.labels
    );
    assert!(saved.favorite);
    assert_eq!(saved.runtime_options, Some(changed));
    Ok(())
}

#[test]
fn resolve_refactor_after_subtask_invalidation_advances_attempts_and_preserves_gen1_artifacts() {
    let (_temp, target) = temp_git_repo();
    let registry = crate::workflows::built_in_registry().unwrap();
    let graph = registry
        .require("plan_implement_review")
        .unwrap()
        .graph(&WorkflowInput {
            user_prompt: "refactor subtask".to_owned(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        })
        .unwrap();
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.set_test_graph(graph.clone());
    metadata.steps = initial_steps(&graph);
    let mut runtime_options = TaskOptions::default();
    runtime_options.refactor_minimum = crate::harness_config::RefactorMinimum::Low;
    runtime_options.refactor_override = Some(true);
    metadata.runtime_options = Some(runtime_options);
    metadata.parent_subtask = Some(crate::artifacts::TaskParentSubtask {
        workflow: Some(crate::artifacts::PlanMember {
            completion: None,
            retry_input: None,
            superseded_through: 0,
            inherited_digest: None,
            refreshed_digest: None,
            review_override: None,
            outcome: "child 2".to_owned(),
            generation: 1,
        }),
        parent_task_id: Uuid::new_v4(),
        index: 1,
        total: 2,
        title: "Child 2".to_owned(),
        previous_sibling_id: None,
    });
    metadata
        .update_step("plan", |step| {
            step.status = StepStatus::Completed;
            step.attempts = 1;
        })
        .unwrap();

    // Generation 1 inserts and executes refactor attempt 1.
    assert!(resolve_refactor(&mut metadata).unwrap());
    assert_eq!(metadata.step("refactor").unwrap().attempts, 0);
    let now = OffsetDateTime::now_utc();
    metadata.record_step_execution_start("plan", 1, now);
    metadata.record_step_execution_start("implement", 1, now);
    metadata
        .update_step("refactor", |step| step.attempts = 1)
        .unwrap();
    let gen1_seq = metadata.record_step_execution_start("refactor", 1, now);
    let gen1_tests_seq = metadata.record_step_execution_start("tests", 1, now);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let gen1_exec = store
        .acquire_execution_for_write("refactor", Some(1))
        .unwrap();
    assert_eq!(gen1_exec.record().sequence, gen1_seq);
    let gen1_prompt = gen1_exec.root().join("prompt.md");
    let gen1_transcript = gen1_exec.root().join("transcript.md");
    fs::create_dir_all(gen1_exec.root()).unwrap();
    fs::write(&gen1_prompt, "gen1 refactor prompt\n").unwrap();
    fs::write(&gen1_transcript, "gen1 refactor transcript\n").unwrap();

    // Generation 2 invalidates child 2 through gen1_tests_seq and drops refactor
    // from active steps until plan completes again.
    let mut metadata = store.read_metadata().unwrap();
    let member = metadata
        .parent_subtask
        .as_mut()
        .unwrap()
        .workflow
        .as_mut()
        .unwrap();
    member.generation = 2;
    member.superseded_through = gen1_tests_seq;
    metadata.steps.retain(|step| step.id != "refactor");
    metadata.record_step_execution_start("plan", 2, now);
    metadata.record_step_execution_start("implement", 2, now);
    store.replace_metadata(&metadata).unwrap();

    // `resolve_refactor` initializes pending.attempts from prior executions.
    assert!(resolve_refactor(&mut metadata).unwrap());
    let refactor = metadata.step("refactor").unwrap();
    assert_eq!(refactor.attempts, 1);
    let refactor_index = metadata
        .steps
        .iter()
        .position(|step| step.id == "refactor")
        .unwrap();
    let tests_index = metadata
        .steps
        .iter()
        .position(|step| step.id == "tests")
        .unwrap();
    assert!(refactor_index < tests_index);
    store.replace_metadata(&metadata).unwrap();

    // Gen 2 refactor attempt 2 gets a new higher-sequence directory.
    let gen2_exec = store
        .acquire_execution_for_write("refactor", Some(2))
        .unwrap();
    assert!(gen2_exec.record().sequence > gen1_seq);
    assert_ne!(gen2_exec.root(), gen1_exec.root());

    // Defense-in-depth: even asking for attempt 1 after `superseded_through`
    // must allocate a fresh execution rather than reusing Gen 1's directory.
    let defense_exec = store
        .acquire_execution_for_write("refactor", Some(1))
        .unwrap();
    assert!(defense_exec.record().sequence > gen1_seq);
    assert_ne!(defense_exec.root(), gen1_exec.root());
    assert_eq!(
        fs::read_to_string(&gen1_prompt).unwrap(),
        "gen1 refactor prompt\n"
    );
    assert_eq!(
        fs::read_to_string(&gen1_transcript).unwrap(),
        "gen1 refactor transcript\n"
    );
}

#[tokio::test]
async fn plan_labeling_applies_canonical_labels_preserves_plan_invocation_and_runs_for_manual_steps()
-> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_refactor_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    fs::create_dir_all(forgra_root(&target))?;
    fs::write(
        crate::runtime_config::tui_document::tui_config_path(&target),
        r#"{"labels":[{"name":"Bug","color":"red"},{"name":"Feature","color":"green"},{"name":"Docs","color":"cyan"}]}"#,
    )?;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text(
                "# Fix parser\n\nRepair bug and add feature.".into(),
            )],
        ),
        (
            "plan_labeling".into(),
            vec![FakeAction::json(
                json!({"labels": ["#bug", "FEATURE", "Bug", "invented"]}),
            )],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone());
    // Manual implement/review skips classification, yet labeling still runs.
    let options = TaskOptions::with_step_harness_overrides([
        (
            "implement".into(),
            crate::task_options::StepHarnessOverride {
                role_selection: Some(crate::task_options::RoleSelection::Manual),
                ..Default::default()
            },
        ),
        (
            "review".into(),
            crate::task_options::StepHarnessOverride {
                role_selection: Some(crate::task_options::RoleSelection::Manual),
                ..Default::default()
            },
        ),
    ])
    .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]);
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "fix parser"),
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let metadata = store.read_metadata()?;
    let requests = fake.requests();
    assert!(
        !requests.iter().any(|r| r.step_id == "plan_difficulty"),
        "classification skipped for Manual steps"
    );
    let plan_req = requests
        .iter()
        .find(|r| r.step_id == "plan")
        .expect("plan request");
    let label_req = requests
        .iter()
        .find(|r| r.step_id == "plan_labeling")
        .expect("plan_labeling request");
    assert_eq!(label_req.harness_role, Some(HarnessRole::Labeling));
    assert_eq!(label_req.permission, PermissionPosture::ReadOnly);
    assert!(label_req.skill.is_none());
    assert!(label_req.image_attachments.is_empty());
    assert_ne!(label_req.cwd, plan_req.cwd);
    assert!(label_req.prompt.contains("Bug, Feature, Docs"));
    assert!(label_req.prompt.contains("Repair bug and add feature."));

    assert_eq!(metadata.labels, vec!["Bug", "Feature"]);
    let plan_step = metadata.step("plan").unwrap();
    assert!(plan_step.warnings.is_empty(), "{:?}", plan_step.warnings);
    assert_eq!(
        plan_step
            .latest_harness_invocation
            .as_ref()
            .map(|inv| inv.step_id.as_str()),
        Some("plan"),
        "plan_labeling must not overwrite Plan's latest_harness_invocation"
    );
    let exec = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        exec.labeling,
        Some(crate::artifacts::PlanLabeling::Labeled {
            labels: vec!["Bug".into(), "Feature".into()],
        })
    );
    let transcript_rec = exec
        .transcripts
        .iter()
        .find(|t| {
            matches!(
                t.request,
                crate::artifacts::TranscriptRequest::Labeling { .. }
            )
        })
        .expect("labeling transcript record");
    assert_eq!(
        transcript_rec.status,
        crate::artifacts::TranscriptStatus::Completed
    );
    let raw = fs::read_to_string(store.latest_execution("plan")?.root().join("labeling.md"))?;
    let visible = crate::artifacts::visible_transcript_text(&raw);
    assert!(
        visible.contains("Labels applied: Bug, Feature."),
        "{visible}"
    );
    assert!(
        visible.contains("Dropped unrecognized labels: invented"),
        "{visible}"
    );
    Ok(())
}

#[tokio::test]
async fn plan_labeling_skips_tracker_github_prelabeled_disabled_empty_settings_and_legacy()
-> Result<()> {
    enum Case {
        Tracker,
        GitHub,
        PreLabeled,
        Disabled,
        EmptySettingsLabels,
        LegacySnapshot,
    }
    for case in [
        Case::Tracker,
        Case::GitHub,
        Case::PreLabeled,
        Case::Disabled,
        Case::EmptySettingsLabels,
        Case::LegacySnapshot,
    ] {
        let (_temp, target) = temp_git_repo();
        if matches!(case, Case::Disabled) {
            crate::harness_config::update_labeling_enabled(&target, false)?;
        }
        if matches!(case, Case::EmptySettingsLabels) {
            fs::create_dir_all(forgra_root(&target))?;
            fs::write(
                crate::runtime_config::tui_document::tui_config_path(&target),
                r#"{"labels":[]}"#,
            )?;
        }
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_difficulty".into(),
                vec![FakeAction::json(json!({
                    "difficulty": 2,
                    "architectural_interactions": 0,
                    "implementation_complexity": 1,
                    "defect_risk": 0,
                    "verification_difficulty": 1,
                    "material_risks": [],
                    "reason": "Small change. Direct verification."
                }))],
            ),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["bug"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake.clone());
        let mut options = TaskOptions::default()
            .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]);
        match case {
            Case::Tracker => {
                options = options.with_tracker_source(crate::connectors::TrackerItemSource {
                    provider: crate::connectors::TrackerProvider::Linear,
                    connector_id: Some("lin".into()),
                    remote_id: "id-1".into(),
                    remote_key: "ENG-1".into(),
                    url: "https://linear.app/team/issue/ENG-1".into(),
                    original_labels: Vec::new(),
                    labels: Vec::new(),
                    label_colors: Default::default(),
                    remote_status: None,
                    remote_assignees: Vec::new(),
                    locally_created: false,
                });
            }
            Case::GitHub => {
                options = options.with_github_source(crate::github::GitHubTaskSource {
                    repo: crate::github::GitHubRepo {
                        owner: "owner".into(),
                        name: "repo".into(),
                    },
                    issue_id: 700,
                    issue_number: 7,
                    issue_url: "https://github.com/owner/repo/issues/7".into(),
                    original_labels: Vec::new(),
                    labels: Vec::new(),
                    label_colors: Default::default(),
                });
            }
            Case::PreLabeled => {
                options = options.with_labels(vec!["chore".into()]);
            }
            _ => {}
        }
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "task"),
            1,
            options,
        )?;
        let store = ArtifactStore::open(&target, prepared.task_id)?;
        if matches!(case, Case::LegacySnapshot) {
            let mut meta = store.read_metadata()?;
            meta.prompt_snapshot
                .as_mut()
                .unwrap()
                .templates
                .remove("workflow.plan_implement_review.labeling");
            store.replace_metadata(&meta)?;
        }
        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        assert!(
            !fake.calls().iter().any(|call| call == "plan_labeling"),
            "unexpected labeling call: {:?}",
            fake.calls()
        );
        let meta = store.read_metadata()?;
        if matches!(case, Case::PreLabeled) {
            assert_eq!(meta.labels, vec!["chore"]);
        } else {
            assert!(meta.labels.is_empty());
        }
    }
    Ok(())
}

#[tokio::test]
async fn plan_labeling_preserves_concurrent_user_labels_and_handles_retry_and_replan() -> Result<()>
{
    struct ConcurrentLabelAdapter {
        target: Utf8PathBuf,
        task_id: std::sync::Mutex<Option<Uuid>>,
        calls: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for ConcurrentLabelAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls.lock().unwrap().push(request.step_id.clone());
            if request.step_id == "plan_labeling" {
                let id = self.task_id.lock().unwrap().unwrap();
                let store = ArtifactStore::open(&self.target, id)?;
                store.update_labels(|labels| {
                    labels.push("urgent".into());
                    Ok(())
                })?;
                return FakeHarnessAdapter::with_actions([(
                    "plan_labeling".into(),
                    vec![FakeAction::json(json!({"labels": ["bug"]}))],
                )])
                .execute(request)
                .await;
            }
            let action = match request.step_id.as_str() {
                "plan" => FakeAction::text("# Plan".into()),
                _ => anyhow::bail!("unexpected {}", request.step_id),
            };
            FakeHarnessAdapter::with_actions([(request.step_id.clone(), vec![action])])
                .execute(request)
                .await
        }
    }

    // 1. Concurrent user edit while plan_labeling is in flight wins.
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_classification_enabled(&target, false)?;
    let adapter = Arc::new(ConcurrentLabelAdapter {
        target: target.clone(),
        task_id: std::sync::Mutex::new(None),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    adapters.insert(HarnessKind::Antigravity, adapter.clone());
    let runner = TaskRunner::new(
        WorkflowRegistry::new(crate::workflows::built_in_workflows())?,
        adapters,
    );
    let prepared = runner.prepare_start_with_options(
        "plan_implement_review",
        workflow_input(&target, "concurrent"),
        1,
        TaskOptions::default()
            .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
    )?;
    *adapter.task_id.lock().unwrap() = Some(prepared.task_id);
    let outcome = runner
        .start_prepared(&target, prepared.task_id, TaskControl::default())
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, prepared.task_id)?;
    let meta = store.read_metadata()?;
    assert_eq!(meta.labels, vec!["urgent"]);
    assert_eq!(
        meta.latest_step_execution("plan").unwrap().labeling,
        Some(crate::artifacts::PlanLabeling::Skipped { warning: None })
    );
    assert!(meta.step("plan").unwrap().warnings.is_empty());

    // 2. Plan retry: attempt 1 returns [] -> attempt 2 labels ["bug"] ->
    // attempt 3 skips labeling because labels are now set; Replan never labels.
    let (_temp2, target2) = temp_git_repo();
    crate::harness_config::update_classification_enabled(&target2, false)?;
    crate::harness_config::update_replan_minimum(
        &target2,
        crate::harness_config::RefactorMinimum::Low,
    )?;
    crate::harness_config::update_refactor_minimum(
        &target2,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![
                FakeAction::text("# Plan 1".into()),
                FakeAction::text("# Plan 2".into()),
                FakeAction::text("# Plan 3".into()),
            ],
        ),
        (
            "plan_labeling".into(),
            vec![
                FakeAction::json(json!({"labels": []})),
                FakeAction::json(json!({"labels": ["bug"]})),
            ],
        ),
        ("replan".into(), vec![FakeAction::text("# Revised".into())]),
        ("implement".into(), vec![implementation_edit("a.txt", "ok")]),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Fix bug"))],
        ),
    ]));
    let runner2 = fake_builtin_runner(fake.clone());
    let outcome = runner2
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target2, "retry flow"),
            1,
            TaskControl::default(),
            TaskOptions::default().with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Manual),
                ("replan".into(), StepAutomationMode::Automatic),
                ("implement".into(), StepAutomationMode::Automatic),
                ("review".into(), StepAutomationMode::Automatic),
                ("git".into(), StepAutomationMode::Automatic),
            ]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let store2 = ArtifactStore::open(&target2, outcome.task_id)?;
    assert!(store2.read_metadata()?.labels.is_empty());
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.as_str() == "plan_labeling")
            .count(),
        1
    );

    // Retry plan (attempt 2): task is still unlabeled, so labeling runs and applies "bug".
    let outcome = runner2
        .retry_step(&target2, outcome.task_id, "plan")
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    assert_eq!(store2.read_metadata()?.labels, vec!["bug"]);
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.as_str() == "plan_labeling")
            .count(),
        2
    );

    // Retry plan (attempt 3): task already carries "bug", so labeling is skipped.
    let outcome = runner2
        .retry_step(&target2, outcome.task_id, "plan")
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    assert_eq!(store2.read_metadata()?.labels, vec!["bug"]);
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.as_str() == "plan_labeling")
            .count(),
        2
    );

    // Approve plan and run replan -> replan never runs labeling.
    accept_plan_approval(&target2, outcome.task_id, "plan")?;
    let outcome = runner2.resume(&target2, outcome.task_id).await?;
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert!(fake.calls().iter().any(|c| c == "replan"));
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.as_str() == "plan_labeling")
            .count(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn plan_labeling_single_attempt_failures_and_interrupted_resume_do_not_block_plan()
-> Result<()> {
    struct TimeoutAdapter(std::sync::Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for TimeoutAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.0.lock().unwrap().push(request.step_id.clone());
            if request.step_id == "plan_labeling" {
                return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out").into());
            }
            FakeHarnessAdapter::with_actions([(
                "plan".into(),
                vec![FakeAction::text("# Plan".into())],
            )])
            .execute(request)
            .await
        }
    }

    for (name, action, expected_status, expected_fragment) in [
        (
            "malformed_json",
            FakeAction::invalid_json("not json".into()),
            crate::artifacts::TranscriptStatus::Failed,
            "non-JSON output",
        ),
        (
            "missing_labels_array",
            FakeAction::json(json!({"other": 1})),
            crate::artifacts::TranscriptStatus::Failed,
            "labels must be an array of strings",
        ),
        (
            "unexpected_question",
            FakeAction::ask_user(crate::harness_adapters::HarnessUserQuestion {
                explain: None,
                question: "Which label?".into(),
                options: Vec::new(),
                kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }),
            crate::artifacts::TranscriptStatus::Failed,
            "unexpected question",
        ),
        (
            "provider_failure",
            FakeAction::fail("provider exploded".into()),
            crate::artifacts::TranscriptStatus::Failed,
            "labeling request failed",
        ),
    ] {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            ("plan_labeling".into(), vec![action]),
        ]));
        let runner = fake_builtin_runner(fake.clone());
        let outcome = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, name),
                1,
                TaskControl::default(),
                TaskOptions::default()
                    .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
            )
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser, "{name}");
        assert_eq!(
            fake.calls()
                .iter()
                .filter(|c| c.as_str() == "plan_labeling")
                .count(),
            1,
            "{name} must not retry"
        );
        let store = ArtifactStore::open(&target, outcome.task_id)?;
        let meta = store.read_metadata()?;
        assert!(meta.labels.is_empty(), "{name}");
        let warnings = &meta.step("plan").unwrap().warnings;
        assert!(
            warnings.iter().any(|w| w.contains(expected_fragment)),
            "{name}: {warnings:?}"
        );
        let exec = meta.latest_step_execution("plan").unwrap();
        assert!(
            matches!(
                exec.labeling,
                Some(crate::artifacts::PlanLabeling::Skipped { warning: Some(_) })
            ),
            "{name}: {:?}",
            exec.labeling
        );
        let rec = exec
            .transcripts
            .iter()
            .find(|t| {
                matches!(
                    t.request,
                    crate::artifacts::TranscriptRequest::Labeling { .. }
                )
            })
            .expect("labeling transcript");
        assert_eq!(rec.status, expected_status, "{name}");
    }

    // Timeout marks transcript TimedOut and completes without blocking.
    let (_temp_t, target_t) = temp_git_repo();
    crate::harness_config::update_classification_enabled(&target_t, false)?;
    let timeout_adapter = Arc::new(TimeoutAdapter(std::sync::Mutex::new(Vec::new())));
    let mut timeout_adapters = HarnessAdapterMap::new();
    timeout_adapters.insert(HarnessKind::Codex, timeout_adapter.clone());
    timeout_adapters.insert(HarnessKind::Antigravity, timeout_adapter.clone());
    let runner_t = TaskRunner::new(
        WorkflowRegistry::new(crate::workflows::built_in_workflows())?,
        timeout_adapters,
    );
    let outcome = runner_t
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target_t, "timeout"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    assert_eq!(
        timeout_adapter
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.as_str() == "plan_labeling")
            .count(),
        1
    );
    let store_t = ArtifactStore::open(&target_t, outcome.task_id)?;
    let meta_t = store_t.read_metadata()?;
    assert!(
        meta_t
            .step("plan")
            .unwrap()
            .warnings
            .iter()
            .any(|w| w.contains("timed out"))
    );
    let rec_t = meta_t
        .latest_step_execution("plan")
        .unwrap()
        .transcripts
        .iter()
        .find(|t| {
            matches!(
                t.request,
                crate::artifacts::TranscriptRequest::Labeling { .. }
            )
        })
        .unwrap();
    assert_eq!(rec_t.status, crate::artifacts::TranscriptStatus::TimedOut);

    // Interrupted Submitted recovery skips without resending.
    let (_temp_i, target_i) = temp_git_repo();
    crate::harness_config::update_classification_enabled(&target_i, false)?;
    let fake_i = Arc::new(FakeHarnessAdapter::with_actions([
        ("plan".into(), vec![FakeAction::text("# Saved plan".into())]),
        (
            "plan_labeling".into(),
            vec![FakeAction::json(json!({"labels": ["bug"]}))],
        ),
    ]));
    let runner_i = fake_builtin_runner(fake_i.clone());
    let prepared = runner_i.prepare_start_with_options(
        "plan_implement_review",
        workflow_input(&target_i, "interrupted"),
        1,
        TaskOptions::default()
            .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
    )?;
    let store_i = ArtifactStore::open(&target_i, prepared.task_id)?;
    let mut meta_i = store_i.read_metadata()?;
    meta_i.status = TaskStatus::Stopped;
    meta_i.step_mut("plan")?.status = StepStatus::Blocked;
    meta_i.step_mut("plan")?.attempts = 1;
    meta_i.record_step_execution_start("plan", 1, OffsetDateTime::now_utc());
    let artifact = store_i.write_markdown_artifact("plan", "# Saved plan")?;
    meta_i.step_mut("plan")?.artifact = Some(artifact);
    meta_i.step_executions[0].labeling = Some(crate::artifacts::PlanLabeling::Submitted);
    let req = crate::artifacts::TranscriptRequest::labeling(2);
    meta_i.step_executions[0]
        .transcripts
        .push(crate::artifacts::AuxiliaryTranscript {
            request: req,
            status: crate::artifacts::TranscriptStatus::Running,
        });
    store_i.append_auxiliary_event(
        &meta_i.step_executions[0],
        req,
        &crate::artifacts::TranscriptEvent::agent("Label task from plan.md\n"),
    )?;
    store_i.replace_metadata(&meta_i)?;
    let resumed = runner_i.resume(&target_i, prepared.task_id).await?;
    assert_eq!(resumed.status, TaskStatus::WaitingForUser);
    assert!(
        fake_i.calls().is_empty(),
        "resumed Submitted labeling must not resend: {:?}",
        fake_i.calls()
    );
    let after = store_i.read_metadata()?;
    assert!(
        after
            .step("plan")
            .unwrap()
            .warnings
            .iter()
            .any(|w| w.contains("interrupted"))
    );
    let exec_i = after.latest_step_execution("plan").unwrap();
    assert!(matches!(
        exec_i.labeling,
        Some(crate::artifacts::PlanLabeling::Skipped { warning: Some(_) })
    ));
    assert_eq!(
        exec_i.transcripts[0].status,
        crate::artifacts::TranscriptStatus::Interrupted
    );
    Ok(())
}

#[tokio::test]
async fn plan_subtask_children_inherit_parent_labels_skip_child_labeling_and_reconcile_after_parent_edit()
-> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_subtasks_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Low,
    )?;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![
                FakeAction::text("# Parent plan\n\nTwo independent deliverables.".into()),
                FakeAction::text("# Child 1 plan".into()),
            ],
        ),
        (
            "plan_difficulty".into(),
            vec![
                FakeAction::json(json!({
                    "difficulty": 8,
                    "architectural_interactions": 2,
                    "implementation_complexity": 2,
                    "defect_risk": 1,
                    "verification_difficulty": 2,
                    "material_risks": [],
                    "reason": "Two parts. Split cleanly.",
                    "no_split_reason": null,
                    "subtasks": [
                        {
                            "id": "part_1",
                            "title": "Part 1",
                            "scope": "Deliver part 1",
                            "verification": "Test part 1",
                            "complexity": "low",
                            "depends_on": []
                        },
                        {
                            "id": "part_2",
                            "title": "Part 2",
                            "scope": "Deliver part 2",
                            "verification": "Test part 2",
                            "complexity": "low",
                            "depends_on": [{"id": "part_1", "reason": "Uses part 1"}]
                        }
                    ]
                })),
                FakeAction::json(json!({
                    "difficulty": 3,
                    "architectural_interactions": 0,
                    "implementation_complexity": 1,
                    "defect_risk": 0,
                    "verification_difficulty": 1,
                    "material_risks": [],
                    "reason": "Single part. Simple verification."
                })),
            ],
        ),
        (
            "plan_labeling".into(),
            vec![FakeAction::json(json!({"labels": ["feature", "tests"]}))],
        ),
        (
            "implement".into(),
            vec![implementation_edit("part1.txt", "part 1")],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Deliver part 1"))],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone());
    let control = TaskControl {
        tui_owned: true,
        ..Default::default()
    };
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "parent subtask labeling"),
            1,
            control,
            TaskOptions::default()
                .with_automation(TaskAutomationMode::Automatic)
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Automatic)]),
        )
        .await?;
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let parent = store.read_metadata()?;
    assert_eq!(parent.labels, vec!["feature", "tests"]);
    plan_subtasks::reconcile(&target, outcome.task_id)?;
    let parent = store.read_metadata()?;
    assert_eq!(parent.status, TaskStatus::WaitingForDependencies);
    let children = &parent.subtasks.as_ref().expect("subtasks created").children;
    assert_eq!(children.len(), 2);
    for child_ref in children {
        let child_meta = ArtifactStore::open(&target, child_ref.task_id)?.read_metadata()?;
        assert_eq!(child_meta.labels, vec!["feature", "tests"]);
    }

    // Editing parent labels after child publication must not break subtask
    // reconciliation when re-verifying already-published child manifests.
    store.update_labels(|labels| {
        labels.push("docs".into());
        Ok(())
    })?;
    let mut recovering = store.read_metadata()?;
    let group = recovering
        .subtasks
        .as_mut()
        .unwrap()
        .workflow
        .as_mut()
        .unwrap();
    group.phase = crate::artifacts::GroupPhase::Preparing;
    group.prepared = 0;
    store.replace_metadata(&recovering)?;
    plan_subtasks::reconcile(&target, outcome.task_id)?;
    let after_reconcile = store.read_metadata()?;
    assert_eq!(after_reconcile.status, TaskStatus::WaitingForDependencies);
    assert_eq!(
        after_reconcile.plan_group().unwrap().phase,
        crate::artifacts::GroupPhase::Executing
    );
    assert!(after_reconcile.plan_group().unwrap().pause.is_none());

    // Running child 1's plan must skip auto-labeling even if child's labels are cleared.
    let child1_id = children[0].task_id;
    let child1_store = ArtifactStore::open(&target, child1_id)?;
    let mut child1_meta = child1_store.update_labels(|labels| {
        labels.clear();
        Ok(())
    })?;
    child1_store.set_task_status(&mut child1_meta, TaskStatus::Queued)?;
    let child_control = TaskControl {
        tui_owned: true,
        ..Default::default()
    };
    let child_outcome = runner
        .start_prepared(&target, child1_id, child_control)
        .await?;
    assert!(
        matches!(
            child_outcome.status,
            TaskStatus::Completed
                | TaskStatus::CompletedPendingDelivery
                | TaskStatus::WaitingForUser
        ),
        "unexpected child status: {:?}",
        child_outcome.status
    );
    assert_eq!(
        fake.calls().iter().filter(|c| c.as_str() == "plan").count(),
        2,
        "child 1 must execute its own plan step"
    );
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.as_str() == "plan_labeling")
            .count(),
        1,
        "child task must never run auto-labeling"
    );
    Ok(())
}

#[test]
fn plan_auxiliary_rate_limit_aggregation_keeps_banner_until_all_clear() {
    let (_temp, target) = temp_git_repo();
    let metadata = TaskMetadata::new(
        "plan_implement_review",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    let coordinator =
        PlanAuxiliaryCoordinator::new(metadata, tokio_util::sync::CancellationToken::new());
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let control = TaskControl {
        event_sender: Some(sender),
        ..Default::default()
    };
    let t1 = std::time::Instant::now();
    let t2 = t1 + Duration::from_secs(1);
    coordinator.record_rate_limit(2, Some(t2), &control);
    coordinator.record_rate_limit(3, Some(t1), &control);
    coordinator.record_rate_limit(2, None, &control);
    coordinator.clear_rate_limit(3, &control);
    coordinator.record_rate_limit(2, Some(t2), &control);
    coordinator.flush_rate_limits(&control);

    let mut emitted = Vec::new();
    while let Ok(TaskEvent::Harness(HarnessStreamEvent::RateLimit {
        step_id,
        started_at,
    })) = receiver.try_recv()
    {
        assert_eq!(step_id, "plan");
        emitted.push(started_at);
    }
    assert_eq!(emitted, vec![Some(t2), Some(t1), None, Some(t2), None]);
}

#[tokio::test]
async fn plan_auxiliary_requests_run_concurrently() -> Result<()> {
    struct BarrierAdapter {
        barrier: Arc<tokio::sync::Barrier>,
        calls: Mutex<Vec<String>>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for BarrierAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls.lock().unwrap().push(request.step_id.clone());
            let usage_for = |read: u64, written: u64, turn_id: &str| {
                (
                    crate::artifacts::StepUsageMetrics {
                        tokens_read: read,
                        tokens_written: written,
                        ..Default::default()
                    },
                    vec![crate::artifacts::RequestUsageRecord {
                        turn_id: Some(turn_id.to_owned()),
                        input_tokens: read,
                        output_tokens: written,
                        ..Default::default()
                    }],
                )
            };
            match request.step_id.as_str() {
                "plan" => {
                    let (usage, request_usage) = usage_for(100, 40, "turn-plan");
                    Ok(HarnessResponse {
                        stdout: "# Plan\n\nDo the work. Verify it.".into(),
                        stderr: String::new(),
                        final_prompt: None,
                        output: Some(HarnessOutput::Markdown(
                            "# Plan\n\nDo the work. Verify it.".into(),
                        )),
                        user_question: None,
                        actual_invocation: None,
                        usage,
                        request_usage,
                    })
                }
                "plan_difficulty" | "plan_labeling" => {
                    tokio::time::timeout(Duration::from_secs(15), self.barrier.wait())
                        .await
                        .map_err(|_| anyhow!("auxiliary requests did not overlap"))?;
                    let (value, usage, request_usage) = if request.step_id == "plan_difficulty" {
                        let (usage, request_usage) = usage_for(25, 10, "turn-diff");
                        (
                            difficulty_response("medium", "Edit a file. Verify it."),
                            usage,
                            request_usage,
                        )
                    } else {
                        let (usage, request_usage) = usage_for(15, 5, "turn-label");
                        (json!({"labels": ["feature"]}), usage, request_usage)
                    };
                    Ok(HarnessResponse {
                        stdout: serde_json::to_string(&value).unwrap(),
                        stderr: String::new(),
                        final_prompt: None,
                        output: Some(HarnessOutput::Json(value)),
                        user_question: None,
                        actual_invocation: None,
                        usage,
                        request_usage,
                    })
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let adapter = Arc::new(BarrierAdapter {
        barrier: Arc::new(tokio::sync::Barrier::new(2)),
        calls: Mutex::new(Vec::new()),
    });
    let runner = aux_test_runner(adapter.clone());
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "concurrent aux"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let calls = adapter.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c == "plan_difficulty"), "{calls:?}");
    assert!(calls.iter().any(|c| c == "plan_labeling"), "{calls:?}");

    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let metadata = store.read_metadata()?;
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert!(
        matches!(
            execution.difficulty,
            Some(crate::artifacts::PlanClassification::Scored(_))
        ),
        "barrier-proven concurrent classification must score: {:?}",
        execution.difficulty
    );
    assert_eq!(metadata.labels, vec!["Feature".to_owned()]);
    let root = store.latest_execution("plan")?.root();
    assert!(root.join("classification.md").exists());
    assert!(root.join("labeling.md").exists());
    let invocations = store.read_harness_invocations("plan")?;
    let mut step_ids: Vec<&str> = invocations.iter().map(|i| i.step_id.as_str()).collect();
    step_ids.sort_unstable();
    assert_eq!(step_ids, ["plan", "plan_difficulty", "plan_labeling"]);
    let mut indexes: Vec<u32> = invocations.iter().map(|i| i.invocation_index).collect();
    indexes.sort_unstable();
    assert_eq!(indexes, [1, 2, 3]);
    let plan_step = metadata.step("plan").unwrap();
    assert_eq!(
        plan_step
            .latest_harness_invocation
            .as_ref()
            .map(|inv| inv.step_id.as_str()),
        Some("plan")
    );
    assert_eq!(
        plan_step.usage,
        crate::artifacts::StepUsageMetrics {
            tokens_read: 140,
            tokens_written: 55,
            ..Default::default()
        }
    );
    let mut turn_ids: Vec<&str> = plan_step
        .request_usage
        .iter()
        .filter_map(|record| record.turn_id.as_deref())
        .collect();
    turn_ids.sort_unstable();
    assert_eq!(turn_ids, ["turn-diff", "turn-label", "turn-plan"]);
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_preflight_rate_limit_blocks_both_until_resume() -> Result<()> {
    struct AuxRateLimitReader {
        block: Arc<std::sync::atomic::AtomicBool>,
        calls: Mutex<Vec<String>>,
    }
    #[async_trait::async_trait]
    impl ProviderRateLimitReader for AuxRateLimitReader {
        async fn check(&self, request: ProviderRateLimitRequest) -> ProviderRateLimitCheck {
            self.calls.lock().unwrap().push(request.step_id.clone());
            if request.step_id == "plan_difficulty"
                && self.block.load(std::sync::atomic::Ordering::SeqCst)
            {
                return ProviderRateLimitCheck::Reached(ProviderRateLimitDetails {
                    provider: request.harness,
                    explicit_reached: true,
                    reset_credits: Default::default(),
                    windows: Vec::new(),
                    detail: Some("scripted reached".into()),
                });
            }
            ProviderRateLimitCheck::Unknown {
                provider: request.harness,
                reason: "test unknown".into(),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    fs::create_dir_all(forgra_root(&target))?;
    fs::write(
        crate::runtime_config::tui_document::tui_config_path(&target),
        r#"{"labels":[{"name":"Feature","color":"green"}]}"#,
    )?;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        ("plan".into(), vec![FakeAction::text("# Plan".into())]),
        (
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response(
                "medium",
                "Edit a file. Verify it.",
            ))],
        ),
        (
            "plan_labeling".into(),
            vec![FakeAction::json(json!({"labels": ["feature"]}))],
        ),
    ]));
    let block = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let reader = Arc::new(AuxRateLimitReader {
        block: block.clone(),
        calls: Mutex::new(Vec::new()),
    });
    let runner = fake_builtin_runner(fake.clone()).with_rate_limit_reader(reader.clone());
    let options = TaskOptions::default()
        .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]);
    let stopped = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "preflight"),
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert_eq!(fake.calls(), ["plan"], "neither auxiliary may be submitted");
    let checks = reader.calls.lock().unwrap().clone();
    assert_eq!(
        checks
            .iter()
            .filter(|c| c.as_str() == "plan_difficulty")
            .count(),
        1,
        "both-Codex preflight checks once on the warm owner: {checks:?}"
    );
    assert_eq!(
        checks
            .iter()
            .filter(|c| c.as_str() == "plan_labeling")
            .count(),
        0,
        "deduped Codex check must not run for labeling: {checks:?}"
    );
    let store = ArtifactStore::open(&target, stopped.task_id)?;
    let metadata = store.read_metadata()?;
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Pending)
    );
    assert_eq!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Pending)
    );
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Blocked);

    block.store(false, std::sync::atomic::Ordering::SeqCst);
    let resumed = runner.resume(&target, stopped.task_id).await?;
    assert_eq!(resumed.status, TaskStatus::WaitingForUser);
    assert!(fake.calls().iter().any(|c| c == "plan_difficulty"));
    assert!(fake.calls().iter().any(|c| c == "plan_labeling"));
    let metadata = store.read_metadata()?;
    assert!(matches!(
        metadata.latest_step_execution("plan").unwrap().difficulty,
        Some(crate::artifacts::PlanClassification::Scored(_))
    ));
    assert_eq!(metadata.labels, vec!["Feature".to_owned()]);
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_warnings_are_ordered_classification_before_labeling() -> Result<()> {
    struct FastLabelingSlowClassification {
        labeling_done_tx: tokio::sync::watch::Sender<bool>,
        labeling_done_rx: tokio::sync::watch::Receiver<bool>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for FastLabelingSlowClassification {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_labeling" => {
                    let _ = self.labeling_done_tx.send(true);
                    Ok(HarnessResponse {
                        stdout: "not json".into(),
                        stderr: String::new(),
                        final_prompt: None,
                        output: None,
                        user_question: None,
                        actual_invocation: None,
                        usage: Default::default(),
                        request_usage: Vec::new(),
                    })
                }
                "plan_difficulty" => {
                    // Wait until labeling has failed fast so completion order
                    // is guaranteed to be labeling first, classification second
                    // (across both initial and repair classification attempts).
                    let mut rx = self.labeling_done_rx.clone();
                    let _ = rx.wait_for(|done| *done).await;
                    Ok(HarnessResponse {
                        stdout: "still not json".into(),
                        stderr: String::new(),
                        final_prompt: None,
                        output: None,
                        user_question: None,
                        actual_invocation: None,
                        usage: Default::default(),
                        request_usage: Vec::new(),
                    })
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let (labeling_done_tx, labeling_done_rx) = tokio::sync::watch::channel(false);
    let runner = aux_test_runner(Arc::new(FastLabelingSlowClassification {
        labeling_done_tx,
        labeling_done_rx,
    }));
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "warning order"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let metadata = store.read_metadata()?;
    let warnings = &metadata.step("plan").unwrap().warnings;
    let class_at = warnings
        .iter()
        .position(|w| w.contains("classifier returned an invalid response"))
        .expect("classification warning");
    let label_at = warnings
        .iter()
        .position(|w| w.contains("labeler returned an invalid response"))
        .expect("labeling warning");
    assert!(
        class_at < label_at,
        "classification warning must precede labeling even when labeling fails first: {warnings:?}"
    );
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert!(matches!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Skipped { .. })
    ));
    assert!(matches!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Skipped { .. })
    ));
    Ok(())
}

struct UnknownRateLimitReader;

#[async_trait::async_trait]
impl ProviderRateLimitReader for UnknownRateLimitReader {
    async fn check(&self, request: ProviderRateLimitRequest) -> ProviderRateLimitCheck {
        ProviderRateLimitCheck::Unknown {
            provider: request.harness,
            reason: "test unknown".into(),
        }
    }
}

fn aux_test_runner(adapter: Arc<dyn crate::harness_adapters::HarnessAdapter>) -> TaskRunner {
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    adapters.insert(HarnessKind::Antigravity, adapter);
    TaskRunner::new(
        WorkflowRegistry::new(crate::workflows::built_in_workflows()).unwrap(),
        adapters,
    )
    .with_rate_limit_reader(Arc::new(UnknownRateLimitReader))
}

fn aux_text_response(text: &str) -> HarnessResponse {
    HarnessResponse {
        stdout: text.to_owned(),
        stderr: String::new(),
        final_prompt: None,
        output: Some(HarnessOutput::Markdown(text.to_owned())),
        user_question: None,
        actual_invocation: None,
        usage: Default::default(),
        request_usage: Vec::new(),
    }
}

fn write_aux_label_config(target: &Utf8Path) -> Result<()> {
    fs::create_dir_all(forgra_root(target))?;
    fs::write(
        crate::runtime_config::tui_document::tui_config_path(target),
        r#"{"labels":[{"name":"Feature","color":"green"}]}"#,
    )?;
    Ok(())
}

#[derive(Debug, Clone)]
struct AuxOwnerRecord {
    step_id: String,
    owner: Option<usize>,
    owner_key: Option<String>,
    cwd: String,
    entry_present: bool,
}

fn owner_info(request: &HarnessRequest) -> (Option<usize>, Option<String>, bool) {
    let Some(owner) = request.execution.workspace.codex_process_owner.as_ref() else {
        return (None, None, false);
    };
    let key = owner.key().to_owned();
    let present = crate::codex_process_pool::CodexProcessPool::global().has_entry(&key);
    (Some(Arc::as_ptr(owner) as usize), Some(key), present)
}

#[tokio::test]
async fn plan_auxiliary_codex_owner_selection_and_pool_cleanup() -> Result<()> {
    struct OwnerAdapter {
        records: Mutex<Vec<AuxOwnerRecord>>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for OwnerAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            let (owner, owner_key, entry_present) = owner_info(&request);
            self.records.lock().unwrap().push(AuxOwnerRecord {
                step_id: request.step_id.clone(),
                owner,
                owner_key,
                cwd: request.cwd.to_string(),
                entry_present,
            });
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_difficulty" => {
                    scripted_json_response(difficulty_response("medium", "Edit a file. Verify it."))
                }
                "plan_labeling" => scripted_json_response(json!({"labels": ["feature"]})),
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let adapter = Arc::new(OwnerAdapter {
        records: Mutex::new(Vec::new()),
    });
    let runner = aux_test_runner(adapter.clone());
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "codex owners"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let records = adapter.records.lock().unwrap().clone();
    let plan = records
        .iter()
        .find(|r| r.step_id == "plan")
        .expect("plan record");
    let difficulty = records
        .iter()
        .find(|r| r.step_id == "plan_difficulty")
        .expect("classification record");
    let labeling = records
        .iter()
        .find(|r| r.step_id == "plan_labeling")
        .expect("labeling record");
    let (plan_owner, diff_owner, label_owner) = (
        plan.owner.expect("plan warm owner"),
        difficulty.owner.expect("classification warm owner"),
        labeling.owner.expect("labeling dedicated owner"),
    );
    assert_eq!(
        diff_owner, plan_owner,
        "classification must reuse the warm task CodexProcessOwner"
    );
    assert_ne!(
        diff_owner, label_owner,
        "both-Codex runs must give labeling a distinct CodexProcessOwner"
    );
    assert_ne!(
        difficulty.cwd, labeling.cwd,
        "isolated tempdirs must differ"
    );
    let plan_key = plan.owner_key.as_deref().expect("plan key");
    let label_key = labeling.owner_key.as_deref().expect("labeling key");
    assert_ne!(plan_key, label_key);
    assert!(
        labeling.entry_present,
        "dedicated labeling pool entry must exist during labeling"
    );
    assert!(
        !Utf8Path::new(&labeling.cwd).exists(),
        "labeling tempdir must be dropped after the run"
    );
    assert!(
        !crate::codex_process_pool::CodexProcessPool::global().has_entry(label_key),
        "dedicated labeling pool entry must be released after the run"
    );
    assert!(
        !crate::codex_process_pool::CodexProcessPool::global().has_entry(plan_key),
        "warm task pool entry must be released after the run"
    );
    Ok(())
}

#[tokio::test]
async fn plan_labeling_only_codex_reuses_warm_owner() -> Result<()> {
    struct OwnerAdapter {
        records: Mutex<Vec<AuxOwnerRecord>>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for OwnerAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            let (owner, owner_key, entry_present) = owner_info(&request);
            self.records.lock().unwrap().push(AuxOwnerRecord {
                step_id: request.step_id.clone(),
                owner,
                owner_key,
                cwd: request.cwd.to_string(),
                entry_present,
            });
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_labeling" => scripted_json_response(json!({"labels": ["feature"]})),
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_classification_enabled(&target, false)?;
    write_aux_label_config(&target)?;
    let adapter = Arc::new(OwnerAdapter {
        records: Mutex::new(Vec::new()),
    });
    let runner = aux_test_runner(adapter.clone());
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "labeling only codex"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let records = adapter.records.lock().unwrap().clone();
    assert!(
        !records.iter().any(|r| r.step_id == "plan_difficulty"),
        "classification disabled: {records:?}"
    );
    let plan = records
        .iter()
        .find(|r| r.step_id == "plan")
        .expect("plan record");
    let labeling = records
        .iter()
        .find(|r| r.step_id == "plan_labeling")
        .expect("labeling record");
    assert_eq!(
        labeling.owner, plan.owner,
        "labeling-only Codex run must reuse the warm task owner"
    );
    assert_eq!(labeling.owner_key, plan.owner_key);
    assert!(labeling.entry_present);
    assert!(!Utf8Path::new(&labeling.cwd).exists());
    assert!(
        !crate::codex_process_pool::CodexProcessPool::global()
            .has_entry(plan.owner_key.as_deref().expect("plan key"))
    );
    Ok(())
}

fn rate_limit_error() -> anyhow::Error {
    anyhow!(
        "{}",
        json!({
            "error": {
                "type": "rate_limit_reached",
                "message": "limit reached"
            }
        })
    )
}

#[tokio::test]
async fn plan_auxiliary_mid_turn_rate_limit_cancels_sibling_and_resume_skips_both() -> Result<()> {
    struct MidTurnAdapter {
        calls: Mutex<Vec<String>>,
        labeling_started: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for MidTurnAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls.lock().unwrap().push(request.step_id.clone());
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_difficulty" => {
                    self.labeling_started.notified().await;
                    Err(rate_limit_error())
                }
                "plan_labeling" => {
                    self.labeling_started.notify_one();
                    request
                        .execution
                        .control
                        .cancellation_token
                        .cancelled()
                        .await;
                    bail!("aborted by user")
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let adapter = Arc::new(MidTurnAdapter {
        calls: Mutex::new(Vec::new()),
        labeling_started: Arc::new(tokio::sync::Notify::new()),
    });
    let runner = aux_test_runner(adapter.clone());
    let stopped = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "mid-turn rate limit"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(stopped.status, TaskStatus::Stopped);
    let store = ArtifactStore::open(&target, stopped.task_id)?;
    let metadata = store.read_metadata()?;
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Blocked);
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Submitted),
        "rate-limited classification stays Submitted"
    );
    assert_eq!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Submitted),
        "cancelled sibling stays Submitted so resume never resends it"
    );
    assert!(metadata.labels.is_empty());
    let classification = execution
        .transcripts
        .iter()
        .find(|t| {
            matches!(
                t.request,
                crate::artifacts::TranscriptRequest::Classification { .. }
            )
        })
        .expect("classification transcript");
    assert_eq!(
        classification.status,
        crate::artifacts::TranscriptStatus::Failed
    );
    let labeling = execution
        .transcripts
        .iter()
        .find(|t| {
            matches!(
                t.request,
                crate::artifacts::TranscriptRequest::Labeling { .. }
            )
        })
        .expect("labeling transcript");
    assert_eq!(
        labeling.status,
        crate::artifacts::TranscriptStatus::Cancelled
    );

    adapter.calls.lock().unwrap().clear();
    let resumed = runner.resume(&target, stopped.task_id).await?;
    assert_eq!(resumed.status, TaskStatus::WaitingForUser);
    assert!(
        adapter.calls.lock().unwrap().is_empty(),
        "interrupted Submitted requests must not be resent: {:?}",
        adapter.calls.lock().unwrap()
    );
    let metadata = store.read_metadata()?;
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert!(matches!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Skipped { .. })
    ));
    assert!(matches!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Skipped { .. })
    ));
    let warnings = &metadata.step("plan").unwrap().warnings;
    assert!(
        warnings.iter().any(|w| w.contains("interrupted")),
        "{warnings:?}"
    );
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_completed_labeling_preserved_when_classification_rate_limited() -> Result<()>
{
    struct PreservedAdapter {
        target: Utf8PathBuf,
        task_id: Mutex<Option<Uuid>>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for PreservedAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_labeling" => scripted_json_response(json!({"labels": ["feature"]})),
                "plan_difficulty" => {
                    let task_id = self
                        .task_id
                        .lock()
                        .unwrap()
                        .expect("task id recorded before start");
                    let store = ArtifactStore::open(&self.target, task_id)?;
                    // Wait until labeling has durably published its labels to disk
                    // before triggering the classification rate limit.
                    for _ in 0..1000 {
                        if store.read_metadata()?.labels == ["Feature".to_owned()] {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    assert_eq!(
                        store.read_metadata()?.labels,
                        vec!["Feature".to_owned()],
                        "labeling must publish before classification fails"
                    );
                    Err(rate_limit_error())
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let adapter = Arc::new(PreservedAdapter {
        target: target.clone(),
        task_id: Mutex::new(None),
    });
    let runner = aux_test_runner(adapter.clone());
    let prepared = runner.prepare_start_with_options(
        "plan_implement_review",
        workflow_input(&target, "completed sibling"),
        1,
        TaskOptions::default()
            .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
    )?;
    *adapter.task_id.lock().unwrap() = Some(prepared.task_id);
    let stopped = runner
        .start_prepared(&target, prepared.task_id, TaskControl::default())
        .await?;
    assert_eq!(stopped.status, TaskStatus::Stopped);
    let store = ArtifactStore::open(&target, stopped.task_id)?;
    let metadata = store.read_metadata()?;
    assert_eq!(
        metadata.labels,
        vec!["Feature".to_owned()],
        "labels published before the sibling hard stop must survive"
    );
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Labeled {
            labels: vec!["Feature".to_owned()]
        })
    );
    assert_eq!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Submitted)
    );

    let resumed = runner.resume(&target, stopped.task_id).await?;
    assert_eq!(resumed.status, TaskStatus::WaitingForUser);
    let metadata = store.read_metadata()?;
    assert_eq!(metadata.labels, vec!["Feature".to_owned()]);
    assert!(matches!(
        metadata.latest_step_execution("plan").unwrap().difficulty,
        Some(crate::artifacts::PlanClassification::Skipped { .. })
    ));
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_external_cancel_settles_both_transcripts() -> Result<()> {
    struct WaitAdapter {
        calls: Mutex<Vec<String>>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for WaitAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls.lock().unwrap().push(request.step_id.clone());
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_difficulty" | "plan_labeling" => {
                    request
                        .execution
                        .control
                        .cancellation_token
                        .cancelled()
                        .await;
                    bail!("aborted by user")
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let adapter = Arc::new(WaitAdapter {
        calls: Mutex::new(Vec::new()),
    });
    let runner = Arc::new(aux_test_runner(adapter.clone()));
    let token = tokio_util::sync::CancellationToken::new();
    let control = TaskControl {
        cancellation_token: token.clone(),
        ..Default::default()
    };
    let spawned_target = target.clone();
    let handle = tokio::spawn(async move {
        runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&spawned_target, "external cancel"),
                1,
                control,
                TaskOptions::default()
                    .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
            )
            .await
    });
    // Wait until both auxiliary requests are in flight.
    for _ in 0..1000 {
        {
            let calls = adapter.calls.lock().unwrap();
            if calls.iter().any(|c| c == "plan_difficulty")
                && calls.iter().any(|c| c == "plan_labeling")
            {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(20), handle).await;
    let result = result
        .expect("cancelled run must settle")
        .expect("task handle");
    match &result {
        Ok(outcome) => assert_ne!(outcome.status, TaskStatus::Completed),
        Err(error) => assert!(
            format!("{error:#}").contains("cancelled"),
            "unexpected cancellation error: {error:#}"
        ),
    }
    let task_id = match &result {
        Ok(outcome) => outcome.task_id,
        Err(_) => {
            // Recover the task id from the single task directory.
            let tasks = fs::read_dir(forgra_root(&target).join("tasks"))?
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().to_string_lossy().parse::<Uuid>().ok())
                .collect::<Vec<_>>();
            assert_eq!(tasks.len(), 1, "expected one task: {tasks:?}");
            tasks[0]
        }
    };
    let store = ArtifactStore::open(&target, task_id)?;
    let metadata = store.read_metadata()?;
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Submitted)
    );
    assert_eq!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Submitted)
    );
    for request_kind in ["classification", "labeling"] {
        let transcript = execution
            .transcripts
            .iter()
            .find(|t| {
                matches!(
                    (request_kind, t.request),
                    (
                        "classification",
                        crate::artifacts::TranscriptRequest::Classification { .. }
                    ) | (
                        "labeling",
                        crate::artifacts::TranscriptRequest::Labeling { .. }
                    )
                )
            })
            .expect("auxiliary transcript");
        assert_eq!(
            transcript.status,
            crate::artifacts::TranscriptStatus::Cancelled,
            "{request_kind} transcript must close Cancelled"
        );
    }
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_read_only_violation_cancels_sibling_and_restores_once() -> Result<()> {
    struct ViolatingAdapter {
        calls: Mutex<Vec<String>>,
        plan_cwd: Mutex<Option<String>>,
        labeling_started: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for ViolatingAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls.lock().unwrap().push(request.step_id.clone());
            match request.step_id.as_str() {
                "plan" => {
                    *self.plan_cwd.lock().unwrap() = Some(request.cwd.to_string());
                    Ok(aux_text_response("# Plan"))
                }
                "plan_difficulty" => {
                    self.labeling_started.notified().await;
                    // Mutate the real task worktree (git top-level of the
                    // Plan process cwd), then return a valid score.
                    let cwd = self
                        .plan_cwd
                        .lock()
                        .unwrap()
                        .clone()
                        .expect("plan cwd recorded");
                    let top = std::process::Command::new("git")
                        .args(["-C", &cwd, "rev-parse", "--show-toplevel"])
                        .output()?;
                    assert!(top.status.success(), "git top-level failed");
                    let root = String::from_utf8_lossy(&top.stdout).trim().to_owned();
                    fs::write(Utf8Path::new(&root).join("violating.txt"), "bad")?;
                    scripted_json_response(difficulty_response("medium", "Edit a file. Verify it."))
                }
                "plan_labeling" => {
                    self.labeling_started.notify_one();
                    request
                        .execution
                        .control
                        .cancellation_token
                        .cancelled()
                        .await;
                    bail!("aborted by user")
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let adapter = Arc::new(ViolatingAdapter {
        calls: Mutex::new(Vec::new()),
        plan_cwd: Mutex::new(None),
        labeling_started: Arc::new(tokio::sync::Notify::new()),
    });
    let runner = aux_test_runner(adapter.clone());
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "ro violation"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::Stopped);
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let metadata = store.read_metadata()?;
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Failed);
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        execution.difficulty, None,
        "violating classification must be cleared for a fresh execution"
    );
    assert_eq!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Submitted),
        "cancelled sibling stays Submitted"
    );
    assert!(
        metadata.labels.is_empty(),
        "violating run must not apply labels"
    );
    let labeling = execution
        .transcripts
        .iter()
        .find(|t| {
            matches!(
                t.request,
                crate::artifacts::TranscriptRequest::Labeling { .. }
            )
        })
        .expect("labeling transcript");
    assert_eq!(
        labeling.status,
        crate::artifacts::TranscriptStatus::Cancelled
    );
    // Worktree restored once: the violating file is gone from the top-level.
    let cwd = adapter.plan_cwd.lock().unwrap().clone().expect("plan cwd");
    let top = std::process::Command::new("git")
        .args(["-C", &cwd, "rev-parse", "--show-toplevel"])
        .output()?;
    let root = String::from_utf8_lossy(&top.stdout).trim().to_owned();
    assert!(
        !Utf8Path::new(&root).join("violating.txt").exists(),
        "baseline must be restored"
    );
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_progress_events_are_suppressed() -> Result<()> {
    struct ProgressAdapter;
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for ProgressAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_difficulty" | "plan_labeling" => {
                    if let Some(sender) = &request.execution.output.event_sender {
                        let _ = sender.send(HarnessStreamEvent::Progress {
                            step_id: request.step_id.clone(),
                            update: crate::agent_progress::Update::Reset,
                        });
                    }
                    if request.step_id == "plan_difficulty" {
                        scripted_json_response(difficulty_response(
                            "medium",
                            "Edit a file. Verify it.",
                        ))
                    } else {
                        scripted_json_response(json!({"labels": ["feature"]}))
                    }
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let runner = aux_test_runner(Arc::new(ProgressAdapter));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let control = TaskControl {
        event_sender: Some(sender),
        ..Default::default()
    };
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "progress suppression"),
            1,
            control,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let mut progress_events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        if let TaskEvent::Harness(HarnessStreamEvent::Progress { step_id, .. }) = event {
            progress_events.push(step_id);
        }
    }
    assert!(
        progress_events.is_empty(),
        "auxiliary Progress must be suppressed, got: {progress_events:?}"
    );
    Ok(())
}

#[tokio::test]
async fn plan_labeling_publishes_immediately_while_classification_repairs() -> Result<()> {
    struct GatedRepairAdapter {
        difficulty_calls: Mutex<usize>,
        repair_started: Arc<std::sync::atomic::AtomicBool>,
        release: Arc<std::sync::atomic::AtomicBool>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for GatedRepairAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_labeling" => scripted_json_response(json!({"labels": ["feature"]})),
                "plan_difficulty" => {
                    let count = {
                        let mut guard = self.difficulty_calls.lock().unwrap();
                        *guard += 1;
                        *guard
                    };
                    if count == 1 {
                        scripted_json_response(json!({"bogus": 1}))
                    } else {
                        self.repair_started
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                        while !self.release.load(std::sync::atomic::Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        scripted_json_response(difficulty_response(
                            "medium",
                            "Edit a file. Verify it.",
                        ))
                    }
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let repair_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let adapter = Arc::new(GatedRepairAdapter {
        difficulty_calls: Mutex::new(0),
        repair_started: repair_started.clone(),
        release: release.clone(),
    });
    let runner = Arc::new(aux_test_runner(adapter));
    let prepared = runner.prepare_start_with_options(
        "plan_implement_review",
        workflow_input(&target, "immediate labels"),
        1,
        TaskOptions::default()
            .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
    )?;
    let task_id = prepared.task_id;
    let spawned_target = target.clone();
    let handle = tokio::spawn(async move {
        runner
            .start_prepared(&spawned_target, task_id, TaskControl::default())
            .await
    });
    let store = ArtifactStore::open(&target, task_id)?;
    let mut observed_before_release = false;
    for _ in 0..1000 {
        if store.read_metadata()?.labels == ["Feature".to_owned()]
            && repair_started.load(std::sync::atomic::Ordering::SeqCst)
        {
            observed_before_release = !release.load(std::sync::atomic::Ordering::SeqCst);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        observed_before_release,
        "labels must be visible from disk while classification repair is still gated"
    );
    release.store(true, std::sync::atomic::Ordering::SeqCst);
    let outcome = tokio::time::timeout(Duration::from_secs(20), handle)
        .await
        .expect("gated run must settle")??;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let metadata = store.read_metadata()?;
    assert_eq!(metadata.labels, vec!["Feature".to_owned()]);
    assert!(matches!(
        metadata.latest_step_execution("plan").unwrap().difficulty,
        Some(crate::artifacts::PlanClassification::Scored(_))
    ));
    Ok(())
}

#[tokio::test]
async fn plan_labeling_concurrent_user_edit_wins_over_published_labels() -> Result<()> {
    struct UserEditAdapter {
        target: Utf8PathBuf,
        task_id: Mutex<Option<Uuid>>,
        difficulty_calls: Mutex<usize>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for UserEditAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_labeling" => {
                    let task_id = self
                        .task_id
                        .lock()
                        .unwrap()
                        .expect("task id recorded before start");
                    let store = ArtifactStore::open(&self.target, task_id)?;
                    store.update_labels(|labels| {
                        labels.push("user-label".to_owned());
                        Ok(())
                    })?;
                    scripted_json_response(json!({"labels": ["feature"]}))
                }
                "plan_difficulty" => {
                    let count = {
                        let mut guard = self.difficulty_calls.lock().unwrap();
                        *guard += 1;
                        *guard
                    };
                    if count == 1 {
                        scripted_json_response(json!({"bogus": 1}))
                    } else {
                        scripted_json_response(difficulty_response(
                            "medium",
                            "Edit a file. Verify it.",
                        ))
                    }
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let adapter = Arc::new(UserEditAdapter {
        target: target.clone(),
        task_id: Mutex::new(None),
        difficulty_calls: Mutex::new(0),
    });
    let runner = aux_test_runner(adapter.clone());
    let prepared = runner.prepare_start_with_options(
        "plan_implement_review",
        workflow_input(&target, "user edit wins"),
        1,
        TaskOptions::default()
            .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
    )?;
    *adapter.task_id.lock().unwrap() = Some(prepared.task_id);
    let outcome = runner
        .start_prepared(&target, prepared.task_id, TaskControl::default())
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, prepared.task_id)?;
    let metadata = store.read_metadata()?;
    assert_eq!(
        metadata.labels,
        vec!["user-label".to_owned()],
        "concurrent user labels must win over the automatic publication"
    );
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Skipped { warning: None })
    );
    assert!(matches!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Scored(_))
    ));
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_mixed_provider_preflight_rate_limit_blocks_both_until_resume() -> Result<()>
{
    struct MixedRateLimitReader {
        block_labeling: Arc<std::sync::atomic::AtomicBool>,
        calls: Mutex<Vec<(String, HarnessKind)>>,
    }
    #[async_trait::async_trait]
    impl ProviderRateLimitReader for MixedRateLimitReader {
        async fn check(&self, request: ProviderRateLimitRequest) -> ProviderRateLimitCheck {
            self.calls
                .lock()
                .unwrap()
                .push((request.step_id.clone(), request.harness));
            if request.step_id == "plan_labeling"
                && self
                    .block_labeling
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                return ProviderRateLimitCheck::Reached(ProviderRateLimitDetails {
                    provider: request.harness,
                    explicit_reached: true,
                    reset_credits: Default::default(),
                    windows: Vec::new(),
                    detail: Some("antigravity quota reached".into()),
                });
            }
            ProviderRateLimitCheck::Available(ProviderRateLimitDetails {
                provider: request.harness,
                explicit_reached: false,
                reset_credits: Default::default(),
                windows: Vec::new(),
                detail: None,
            })
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    crate::harness_config::update_role_profile(&target, HarnessRole::Labeling, |profile| {
        profile.harness = HarnessKind::Antigravity;
        profile.model = Some("gemini-3-flash".to_owned());
        profile.effort = None;
    })?;
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    struct MixedBarrierAdapter {
        barrier: Arc<tokio::sync::Barrier>,
        calls: Mutex<Vec<(String, HarnessKind)>>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for MixedBarrierAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            self.calls
                .lock()
                .unwrap()
                .push((request.step_id.clone(), request.harness));
            match request.step_id.as_str() {
                "plan" => Ok(aux_text_response("# Plan")),
                "plan_difficulty" => {
                    tokio::time::timeout(Duration::from_secs(15), self.barrier.wait())
                        .await
                        .map_err(|_| anyhow!("mixed-provider auxiliaries did not overlap"))?;
                    scripted_json_response(difficulty_response("medium", "Edit a file. Verify it."))
                }
                "plan_labeling" => {
                    tokio::time::timeout(Duration::from_secs(15), self.barrier.wait())
                        .await
                        .map_err(|_| anyhow!("mixed-provider auxiliaries did not overlap"))?;
                    scripted_json_response(json!({"labels": ["feature"]}))
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let adapter = Arc::new(MixedBarrierAdapter {
        barrier,
        calls: Mutex::new(Vec::new()),
    });
    let block_labeling = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let reader = Arc::new(MixedRateLimitReader {
        block_labeling: block_labeling.clone(),
        calls: Mutex::new(Vec::new()),
    });
    let runner = aux_test_runner(adapter.clone()).with_rate_limit_reader(reader.clone());
    let stopped = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "mixed preflight"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert_eq!(
        adapter
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<Vec<_>>(),
        ["plan"],
        "neither auxiliary may be submitted when labeling pre-flight fails"
    );
    let checks = reader.calls.lock().unwrap().clone();
    assert!(
        checks.contains(&("plan_difficulty".into(), HarnessKind::Codex)),
        "{checks:?}"
    );
    assert!(
        checks.contains(&("plan_labeling".into(), HarnessKind::Antigravity)),
        "{checks:?}"
    );
    let store = ArtifactStore::open(&target, stopped.task_id)?;
    let metadata = store.read_metadata()?;
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Pending)
    );
    assert_eq!(
        execution.labeling,
        Some(crate::artifacts::PlanLabeling::Pending)
    );

    block_labeling.store(false, std::sync::atomic::Ordering::SeqCst);
    let resumed = runner.resume(&target, stopped.task_id).await?;
    assert_eq!(resumed.status, TaskStatus::WaitingForUser);
    let metadata = store.read_metadata()?;
    assert!(matches!(
        metadata.latest_step_execution("plan").unwrap().difficulty,
        Some(crate::artifacts::PlanClassification::Scored(_))
    ));
    assert_eq!(metadata.labels, vec!["Feature".to_owned()]);
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_partial_and_interrupted_resume_matrix_and_imported_plan() -> Result<()> {
    // Helper to prepare a stopped task whose plan.md is saved on disk with custom
    // auxiliary states for partial/interrupted resume testing.
    let prepare_partial = |target: &Utf8Path,
                           difficulty: Option<crate::artifacts::PlanClassification>,
                           labeling: Option<crate::artifacts::PlanLabeling>,
                           running_transcripts: bool|
     -> Result<(Uuid, ArtifactStore)> {
        write_aux_label_config(target)?;
        let runner = aux_test_runner(Arc::new(FakeHarnessAdapter::default()));
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(target, "partial resume"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        let store = ArtifactStore::open(target, prepared.task_id)?;
        let mut metadata = store.read_metadata()?;
        metadata.step_mut("plan")?.attempts = 1;
        metadata.record_step_execution_start("plan", 1, OffsetDateTime::now_utc());
        let artifact = store.write_markdown_artifact("plan", "# Saved Plan\n\nDo it.")?;
        metadata.update_step("plan", |step| {
            step.status = StepStatus::Blocked;
            step.artifact = Some(artifact);
        })?;
        let execution = metadata
            .step_executions
            .iter_mut()
            .rev()
            .find(|e| e.step_id == "plan")
            .unwrap();
        execution.difficulty = difficulty;
        execution.labeling = labeling;
        if running_transcripts {
            execution
                .transcripts
                .push(crate::artifacts::AuxiliaryTranscript {
                    request: crate::artifacts::TranscriptRequest::classification(2),
                    status: crate::artifacts::TranscriptStatus::Running,
                });
            execution
                .transcripts
                .push(crate::artifacts::AuxiliaryTranscript {
                    request: crate::artifacts::TranscriptRequest::labeling(3),
                    status: crate::artifacts::TranscriptStatus::Running,
                });
        }
        store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
        Ok((prepared.task_id, store))
    };

    // Case A: difficulty = Scored + labeling = Pending -> only labeling runs.
    {
        let (_temp, target) = temp_git_repo();
        let scored = crate::artifacts::Assessment::parse(&difficulty_response(
            "medium",
            "Edit a file. Verify it.",
        ))
        .unwrap();
        let (task_id, store) = prepare_partial(
            &target,
            Some(scored),
            Some(crate::artifacts::PlanLabeling::Pending),
            false,
        )?;
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "plan_labeling".into(),
            vec![FakeAction::json(json!({"labels": ["feature"]}))],
        )]));
        let runner = aux_test_runner(fake.clone());
        let outcome = runner.resume(&target, task_id).await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        assert_eq!(fake.calls(), ["plan_labeling"]);
        let metadata = store.read_metadata()?;
        assert_eq!(metadata.labels, vec!["Feature".to_owned()]);
    }

    // Case B: difficulty = Pending + labeling = Labeled -> only classification runs.
    {
        let (_temp, target) = temp_git_repo();
        let (task_id, store) = prepare_partial(
            &target,
            Some(crate::artifacts::PlanClassification::Pending),
            Some(crate::artifacts::PlanLabeling::Labeled {
                labels: vec!["Feature".to_owned()],
            }),
            false,
        )?;
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response(
                "medium",
                "Edit a file. Verify it.",
            ))],
        )]));
        let runner = aux_test_runner(fake.clone());
        let outcome = runner.resume(&target, task_id).await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        assert_eq!(fake.calls(), ["plan_difficulty"]);
        let metadata = store.read_metadata()?;
        assert!(matches!(
            metadata.latest_step_execution("plan").unwrap().difficulty,
            Some(crate::artifacts::PlanClassification::Scored(_))
        ));
    }

    // Case C: difficulty = Submitted + labeling = Submitted -> both transition to
    // Skipped with Interrupted transcripts without invoking the adapter.
    {
        let (_temp, target) = temp_git_repo();
        let (task_id, store) = prepare_partial(
            &target,
            Some(crate::artifacts::PlanClassification::Submitted),
            Some(crate::artifacts::PlanLabeling::Submitted),
            true,
        )?;
        let fake = Arc::new(FakeHarnessAdapter::default());
        let runner = aux_test_runner(fake.clone());
        let outcome = runner.resume(&target, task_id).await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        assert!(
            fake.calls().is_empty(),
            "interrupted submissions must not invoke adapter: {:?}",
            fake.calls()
        );
        let metadata = store.read_metadata()?;
        let execution = metadata.latest_step_execution("plan").unwrap();
        assert!(matches!(
            execution.difficulty,
            Some(crate::artifacts::PlanClassification::Skipped { .. })
        ));
        assert!(matches!(
            execution.labeling,
            Some(crate::artifacts::PlanLabeling::Skipped { .. })
        ));
        assert!(
            execution
                .transcripts
                .iter()
                .all(|t| { t.status == crate::artifacts::TranscriptStatus::Interrupted })
        );
        let warnings = &metadata.step("plan").unwrap().warnings;
        let class_at = warnings
            .iter()
            .position(|w| w.contains("Difficulty unavailable because submission was interrupted."))
            .expect("classification interruption warning");
        let label_at = warnings
            .iter()
            .position(|w| w.contains("Task labels unavailable because submission was interrupted."))
            .expect("labeling interruption warning");
        assert!(class_at < label_at, "{warnings:?}");
    }

    // Case D: Imported interactive Plan with both required -> runs both concurrently.
    {
        struct ImportedBarrierAdapter {
            barrier: Arc<tokio::sync::Barrier>,
            calls: Mutex<Vec<String>>,
        }
        #[async_trait::async_trait]
        impl crate::harness_adapters::HarnessAdapter for ImportedBarrierAdapter {
            async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
                self.calls.lock().unwrap().push(request.step_id.clone());
                match request.step_id.as_str() {
                    "plan_difficulty" => {
                        tokio::time::timeout(Duration::from_secs(15), self.barrier.wait())
                            .await
                            .map_err(|_| anyhow!("imported plan auxiliaries did not overlap"))?;
                        scripted_json_response(difficulty_response(
                            "medium",
                            "Edit a file. Verify it.",
                        ))
                    }
                    "plan_labeling" => {
                        tokio::time::timeout(Duration::from_secs(15), self.barrier.wait())
                            .await
                            .map_err(|_| anyhow!("imported plan auxiliaries did not overlap"))?;
                        scripted_json_response(json!({"labels": ["feature"]}))
                    }
                    other => bail!("unexpected step {other}"),
                }
            }
        }

        let (_temp, target) = temp_git_repo();
        write_aux_label_config(&target)?;
        let adapter = Arc::new(ImportedBarrierAdapter {
            barrier: Arc::new(tokio::sync::Barrier::new(2)),
            calls: Mutex::new(Vec::new()),
        });
        let runner = aux_test_runner(adapter.clone());
        let transcript = crate::artifacts::encode_transcript_event(
            &crate::artifacts::TranscriptEvent::agent("Imported plan"),
        )?;
        let id = runner.prepare_interactive_plan(
            &target,
            workflow_input(&target, "imported concurrent aux"),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
            InteractivePlan {
                plan: "## Imported plan\n- implement it".into(),
                transcript,
                source: json!({}),
                attachments: Vec::new(),
            },
        )?;
        let outcome = runner
            .start_prepared(&target, id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        let calls = adapter.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls.iter().any(|c| c == "plan_difficulty"));
        assert!(calls.iter().any(|c| c == "plan_labeling"));
        let store = ArtifactStore::open(&target, id)?;
        let metadata = store.read_metadata()?;
        assert!(matches!(
            metadata.latest_step_execution("plan").unwrap().difficulty,
            Some(crate::artifacts::PlanClassification::Scored(_))
        ));
        assert_eq!(metadata.labels, vec!["Feature".to_owned()]);
    }
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_labeling_read_only_violation_cancels_classification_and_never_applies_labels()
-> Result<()> {
    struct LabelingViolatingAdapter {
        plan_cwd: Mutex<Option<String>>,
        classification_started: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl crate::harness_adapters::HarnessAdapter for LabelingViolatingAdapter {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            match request.step_id.as_str() {
                "plan" => {
                    *self.plan_cwd.lock().unwrap() = Some(request.cwd.to_string());
                    Ok(aux_text_response("# Plan"))
                }
                "plan_difficulty" => {
                    self.classification_started.notify_one();
                    request
                        .execution
                        .control
                        .cancellation_token
                        .cancelled()
                        .await;
                    bail!("aborted by user")
                }
                "plan_labeling" => {
                    self.classification_started.notified().await;
                    let cwd = self
                        .plan_cwd
                        .lock()
                        .unwrap()
                        .clone()
                        .expect("plan cwd recorded");
                    let top = std::process::Command::new("git")
                        .args(["-C", &cwd, "rev-parse", "--show-toplevel"])
                        .output()?;
                    assert!(top.status.success(), "git top-level failed");
                    let root = String::from_utf8_lossy(&top.stdout).trim().to_owned();
                    fs::write(Utf8Path::new(&root).join("label-violating.txt"), "bad")?;
                    scripted_json_response(json!({"labels": ["feature"]}))
                }
                other => bail!("unexpected step {other}"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    write_aux_label_config(&target)?;
    let adapter = Arc::new(LabelingViolatingAdapter {
        plan_cwd: Mutex::new(None),
        classification_started: Arc::new(tokio::sync::Notify::new()),
    });
    let runner = aux_test_runner(adapter.clone());
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "labeling ro violation"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::Stopped);
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let metadata = store.read_metadata()?;
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Failed);
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(
        execution.labeling, None,
        "violating labeling must be cleared for a fresh execution"
    );
    assert!(
        metadata.labels.is_empty(),
        "violating labeling must never apply labels"
    );
    assert_eq!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Submitted),
        "cancelled classification sibling stays Submitted"
    );
    let classification = execution
        .transcripts
        .iter()
        .find(|t| {
            matches!(
                t.request,
                crate::artifacts::TranscriptRequest::Classification { .. }
            )
        })
        .expect("classification transcript");
    assert_eq!(
        classification.status,
        crate::artifacts::TranscriptStatus::Cancelled
    );
    let cwd = adapter.plan_cwd.lock().unwrap().clone().expect("plan cwd");
    let top = std::process::Command::new("git")
        .args(["-C", &cwd, "rev-parse", "--show-toplevel"])
        .output()?;
    let root = String::from_utf8_lossy(&top.stdout).trim().to_owned();
    assert!(
        !Utf8Path::new(&root).join("label-violating.txt").exists(),
        "baseline must be restored"
    );
    Ok(())
}

#[tokio::test]
async fn plan_auxiliary_end_to_end_rate_limit_aggregation_and_question_event_closes_audit()
-> Result<()> {
    // Part A: overlapping RateLimit events across both concurrent auxiliary
    // requests stay active until the last rate-limited branch finishes.
    {
        let t1 = std::time::Instant::now();
        let t2 = t1 + Duration::from_secs(2);
        struct RateLimitStreamAdapter {
            t1: std::time::Instant,
            t2: std::time::Instant,
            both_limited: Arc<tokio::sync::Barrier>,
            difficulty_cleared: Arc<tokio::sync::Notify>,
        }
        #[async_trait::async_trait]
        impl crate::harness_adapters::HarnessAdapter for RateLimitStreamAdapter {
            async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
                let sender = request.execution.output.event_sender.clone();
                match request.step_id.as_str() {
                    "plan" => Ok(aux_text_response("# Plan")),
                    "plan_difficulty" => {
                        if let Some(sender) = &sender {
                            let _ = sender.send(HarnessStreamEvent::RateLimit {
                                step_id: request.step_id.clone(),
                                started_at: Some(self.t1),
                            });
                        }
                        self.both_limited.wait().await;
                        // Give the runner loop a chance to process both Some events.
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        if let Some(sender) = &sender {
                            let _ = sender.send(HarnessStreamEvent::RateLimit {
                                step_id: request.step_id.clone(),
                                started_at: None,
                            });
                        }
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        self.difficulty_cleared.notify_one();
                        scripted_json_response(difficulty_response(
                            "medium",
                            "Edit a file. Verify it.",
                        ))
                    }
                    "plan_labeling" => {
                        if let Some(sender) = &sender {
                            let _ = sender.send(HarnessStreamEvent::RateLimit {
                                step_id: request.step_id.clone(),
                                started_at: Some(self.t2),
                            });
                        }
                        self.both_limited.wait().await;
                        self.difficulty_cleared.notified().await;
                        // Exit without sending RateLimit(None) explicitly;
                        // clear_rate_limit must clear the banner on completion.
                        scripted_json_response(json!({"labels": ["feature"]}))
                    }
                    other => bail!("unexpected step {other}"),
                }
            }
        }

        let (_temp, target) = temp_git_repo();
        write_aux_label_config(&target)?;
        let runner = aux_test_runner(Arc::new(RateLimitStreamAdapter {
            t1,
            t2,
            both_limited: Arc::new(tokio::sync::Barrier::new(2)),
            difficulty_cleared: Arc::new(tokio::sync::Notify::new()),
        }));
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let control = TaskControl {
            event_sender: Some(sender),
            ..Default::default()
        };
        let outcome = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, "e2e rate limit aggregation"),
                1,
                control,
                TaskOptions::default()
                    .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
            )
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        let mut emitted = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            if let TaskEvent::Harness(HarnessStreamEvent::RateLimit {
                step_id,
                started_at,
            }) = event
            {
                assert_eq!(step_id, "plan");
                emitted.push(started_at);
            }
        }
        assert!(
            emitted.contains(&Some(t1)),
            "earliest rate-limit start must be forwarded: {emitted:?}"
        );
        assert!(
            emitted.contains(&Some(t2)),
            "banner must transition to remaining labeling rate limit rather than clearing early: {emitted:?}"
        );
        assert_eq!(
            emitted.last().copied(),
            Some(None),
            "banner must clear once both branches finish: {emitted:?}"
        );
        assert_eq!(
            emitted.iter().filter(|at| at.is_none()).count(),
            1,
            "banner must emit a single None clear after both branches clear: {emitted:?}"
        );
    }

    // Part B: an unexpected UserQuestion stream event during an auxiliary
    // request degrades cleanly AND closes its harness-invocations.json audit
    // record as Failed (never leaving it stuck Running).
    {
        struct QuestionEventAdapter;
        #[async_trait::async_trait]
        impl crate::harness_adapters::HarnessAdapter for QuestionEventAdapter {
            async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
                match request.step_id.as_str() {
                    "plan" => Ok(aux_text_response("# Plan")),
                    "plan_difficulty" => scripted_json_response(difficulty_response(
                        "medium",
                        "Edit a file. Verify it.",
                    )),
                    "plan_labeling" => {
                        if let Some(sender) = &request.execution.output.event_sender {
                            let _ = sender.send(HarnessStreamEvent::UserQuestion {
                                step_id: request.step_id.clone(),
                                batch: crate::harness_adapters::HarnessUserQuestion {
                                    explain: None,
                                    question: "Which label?".into(),
                                    options: Vec::new(),
                                    kind:
                                        crate::harness_adapters::HarnessQuestionKind::Clarification,
                                    restored_indices: Vec::new(),
                                }
                                .into(),
                            });
                        }
                        // Yield so the runner observes the stream event before exit.
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        scripted_json_response(json!({"labels": ["feature"]}))
                    }
                    other => bail!("unexpected step {other}"),
                }
            }
        }

        let (_temp, target) = temp_git_repo();
        write_aux_label_config(&target)?;
        let runner = aux_test_runner(Arc::new(QuestionEventAdapter));
        let outcome = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, "question stream event closes audit"),
                1,
                TaskControl::default(),
                TaskOptions::default()
                    .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
            )
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        let store = ArtifactStore::open(&target, outcome.task_id)?;
        let invocations = store.read_harness_invocations("plan")?;
        let labeling_audit = invocations
            .iter()
            .find(|inv| inv.step_id == "plan_labeling")
            .expect("labeling audit record");
        assert_eq!(
            labeling_audit.status,
            crate::artifacts::HarnessInvocationStatus::Failed,
            "event-aborted auxiliary invocation must close as Failed, not stay Running"
        );
        assert!(labeling_audit.completed_at.is_some());
    }
    Ok(())
}

#[tokio::test]
async fn plan_labeling_syncs_locally_created_tracker_labels_across_providers_and_race_orderings()
-> Result<()> {
    use crate::connectors::{
        ConnectorConfig, CreateJiraIssueRequest, CreateLinearIssueRequest, JiraApi, JiraIssue,
        JiraIssueFields, JiraStatus, JiraStatusCategory, JiraTransition, JiraUser, LinearApi,
        LinearIssue, LinearIssueLabel, LinearTeam, LinearTeamWorkflowState, LinearUser,
        LinearWorkflowState, TrackerClaimClients, TrackerConnectorConfig, TrackerProvider,
        UpdateLinearIssueRequest, create_tracker_issue_for_local_task, load_connector_state,
        save_connector_config,
    };
    use crate::github::{
        CreateGitHubIssueRequest, CreateGitHubPullRequestRequest, GitHubApi, GitHubIssue,
        GitHubIssueComment, GitHubLabel, GitHubPullRequest, GitHubPullRequestAttachmentOutcome,
        GitHubPullRequestWithAttachmentsRequest, GitHubRepo, GitHubRepository, GitHubUser,
    };
    use std::sync::Mutex;

    #[derive(Default)]
    struct LabelSyncGitHubApi {
        created_labels: Mutex<Vec<(GitHubRepo, String, String)>>,
        added_labels: Mutex<Vec<(GitHubRepo, u64, Vec<String>)>>,
        call_order: Mutex<Vec<String>>,
        create_label_err: Option<String>,
        add_err: Option<String>,
    }

    impl GitHubApi for LabelSyncGitHubApi {
        fn authenticated_user(&self) -> Result<GitHubUser> {
            Ok(GitHubUser {
                login: "octocat".to_owned(),
            })
        }
        fn get_issue(&self, repo: &GitHubRepo, issue_number: u64) -> Result<GitHubIssue> {
            Ok(GitHubIssue {
                id: 7000 + issue_number,
                number: issue_number,
                title: "Issue".to_owned(),
                body: Some("Body".to_owned()),
                html_url: format!("https://github.com/{}/issues/{issue_number}", repo.slug()),
                labels: vec![GitHubLabel {
                    name: "forgra".to_owned(),
                    color: None,
                    description: None,
                }],
                pull_request: None,
                state: Some("open".to_owned()),
                assignee: None,
                assignees: Vec::new(),
            })
        }
        fn add_issue_assignees(
            &self,
            repo: &GitHubRepo,
            issue_number: u64,
            _assignees: &[String],
        ) -> Result<GitHubIssue> {
            self.get_issue(repo, issue_number)
        }
        fn add_issue_labels(
            &self,
            repo: &GitHubRepo,
            issue_number: u64,
            labels: &[String],
        ) -> Result<Vec<GitHubLabel>> {
            self.call_order
                .lock()
                .unwrap()
                .push("add_issue_labels".to_owned());
            if let Some(err) = &self.add_err {
                bail!("{err}");
            }
            self.added_labels
                .lock()
                .unwrap()
                .push((repo.clone(), issue_number, labels.to_vec()));
            Ok(labels
                .iter()
                .cloned()
                .map(|name| GitHubLabel {
                    name,
                    color: Some("d73a4a".to_owned()),
                    description: None,
                })
                .collect())
        }
        fn create_label(&self, repo: &GitHubRepo, name: &str, color_hex: &str) -> Result<()> {
            self.call_order
                .lock()
                .unwrap()
                .push(format!("create_label:{name}:{color_hex}"));
            self.created_labels.lock().unwrap().push((
                repo.clone(),
                name.to_owned(),
                color_hex.to_owned(),
            ));
            if let Some(err) = &self.create_label_err {
                bail!("{err}");
            }
            Ok(())
        }
        fn remove_issue_label(&self, _: &GitHubRepo, _: u64, _: &str) -> Result<()> {
            Ok(())
        }
        fn list_repository_labels(&self, _: &GitHubRepo) -> Result<Vec<GitHubLabel>> {
            Ok(Vec::new())
        }
        fn list_open_issues(&self, _: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
            Ok(Vec::new())
        }
        fn create_issue(
            &self,
            repo: &GitHubRepo,
            req: &CreateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            Ok(GitHubIssue {
                id: 7042,
                number: 42,
                title: req.title.clone(),
                body: Some(req.body.clone()),
                html_url: format!("https://github.com/{}/issues/42", repo.slug()),
                labels: req
                    .labels
                    .iter()
                    .cloned()
                    .map(|name| GitHubLabel {
                        name,
                        color: None,
                        description: None,
                    })
                    .collect(),
                pull_request: None,
                state: Some("open".to_owned()),
                assignee: None,
                assignees: Vec::new(),
            })
        }
        fn update_issue(
            &self,
            _: &GitHubRepo,
            _: u64,
            _: &crate::github::UpdateGitHubIssueRequest,
        ) -> Result<GitHubIssue> {
            bail!("unused")
        }
        fn repository(&self, _: &GitHubRepo) -> Result<GitHubRepository> {
            bail!("unused")
        }
        fn list_open_pull_requests_for_branch(
            &self,
            _: &GitHubRepo,
            _: &str,
        ) -> Result<Vec<GitHubPullRequest>> {
            bail!("unused")
        }
        fn create_pull_request(
            &self,
            _: &GitHubRepo,
            _: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            bail!("unused")
        }
        fn update_pull_request(
            &self,
            _: &GitHubRepo,
            _: u64,
            _: &CreateGitHubPullRequestRequest,
        ) -> Result<GitHubPullRequest> {
            bail!("unused")
        }
        fn close_issue(&self, _: &GitHubRepo, _: u64) -> Result<GitHubIssue> {
            bail!("unused")
        }
        fn create_issue_comment(
            &self,
            _: &GitHubRepo,
            _: u64,
            _: &str,
        ) -> Result<GitHubIssueComment> {
            bail!("unused")
        }
        fn update_issue_comment(
            &self,
            _: &GitHubRepo,
            _: u64,
            _: &str,
        ) -> Result<Option<GitHubIssueComment>> {
            bail!("unused")
        }
        fn get_pull_request_body(&self, _: &GitHubRepo, _: u64) -> Result<Option<String>> {
            bail!("unused")
        }
        fn create_pull_request_with_attachments(
            &self,
            _: &GitHubRepo,
            _: &GitHubPullRequestWithAttachmentsRequest,
        ) -> Result<GitHubPullRequestAttachmentOutcome> {
            bail!("unused")
        }
        fn update_pull_request_with_attachments(
            &self,
            _: &GitHubRepo,
            _: u64,
            _: &GitHubPullRequestWithAttachmentsRequest,
        ) -> Result<GitHubPullRequestAttachmentOutcome> {
            bail!("unused")
        }
    }

    #[derive(Default)]
    struct LabelSyncLinearApi {
        updates: Mutex<Vec<UpdateLinearIssueRequest>>,
    }

    impl LinearApi for LabelSyncLinearApi {
        fn viewer(&self) -> Result<LinearUser> {
            Ok(LinearUser {
                id: "u-1".to_owned(),
                name: Some("Alice".to_owned()),
                email: None,
            })
        }
        fn get_issue(&self, issue_id: &str) -> Result<LinearIssue> {
            Ok(LinearIssue {
                id: issue_id.to_owned(),
                identifier: "ENG-42".to_owned(),
                title: "Issue".to_owned(),
                description: None,
                url: Some("https://linear.app/acme/issue/ENG-42".to_owned()),
                labels: Vec::new(),
                state: None,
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
        fn update_issue(&self, request: &UpdateLinearIssueRequest) -> Result<LinearIssue> {
            self.updates.lock().unwrap().push(request.clone());
            Ok(LinearIssue {
                id: request.issue_id.clone(),
                identifier: "ENG-42".to_owned(),
                title: "Issue".to_owned(),
                description: None,
                url: Some("https://linear.app/acme/issue/ENG-42".to_owned()),
                labels: request
                    .added_label_ids
                    .iter()
                    .map(|id| LinearIssueLabel {
                        id: id.clone(),
                        name: if id == "lbl-bug" {
                            "bug".to_owned()
                        } else {
                            id.clone()
                        },
                        color: None,
                        description: None,
                        is_group: false,
                        team_id: Some("team-1".to_owned()),
                    })
                    .collect(),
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
            Ok(vec![
                LinearIssueLabel {
                    id: "lbl-forgra".to_owned(),
                    name: "forgra".to_owned(),
                    color: None,
                    description: None,
                    is_group: false,
                    team_id: Some("team-1".to_owned()),
                },
                LinearIssueLabel {
                    id: "lbl-bug".to_owned(),
                    name: "bug".to_owned(),
                    color: None,
                    description: None,
                    is_group: false,
                    team_id: Some("team-1".to_owned()),
                },
            ])
        }
        fn create_issue(&self, req: &CreateLinearIssueRequest) -> Result<LinearIssue> {
            Ok(LinearIssue {
                id: "lin-42".to_owned(),
                identifier: "ENG-42".to_owned(),
                title: req.title.clone(),
                description: Some(req.description.clone()),
                url: Some("https://linear.app/acme/issue/ENG-42".to_owned()),
                labels: vec![LinearIssueLabel {
                    id: "lbl-forgra".to_owned(),
                    name: "forgra".to_owned(),
                    color: None,
                    description: None,
                    is_group: false,
                    team_id: Some("team-1".to_owned()),
                }],
                state: None,
                assignee: None,
                team_id: Some("team-1".to_owned()),
            })
        }
        fn create_comment(&self, _: &str, _: &str) -> Result<crate::connectors::LinearComment> {
            bail!("unused")
        }
        fn update_comment(
            &self,
            _: &str,
            _: &str,
        ) -> Result<Option<crate::connectors::LinearComment>> {
            bail!("unused")
        }
    }

    #[derive(Default)]
    struct LabelSyncJiraApi {
        added_labels: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl JiraApi for LabelSyncJiraApi {
        fn myself(&self) -> Result<JiraUser> {
            Ok(JiraUser {
                account_id: "acct-1".to_owned(),
                display_name: Some("Alice".to_owned()),
                email_address: None,
            })
        }
        fn get_issue(&self, key: &str) -> Result<JiraIssue> {
            Ok(JiraIssue {
                id: "10042".to_owned(),
                key: key.to_owned(),
                fields: JiraIssueFields::default(),
            })
        }
        fn list_transitions(&self, _: &str) -> Result<Vec<JiraTransition>> {
            Ok(vec![JiraTransition {
                id: "21".to_owned(),
                name: "Start".to_owned(),
                to: JiraStatus {
                    name: "In Progress".to_owned(),
                    status_category: Some(JiraStatusCategory {
                        key: "indeterminate".to_owned(),
                        name: Some("In Progress".to_owned()),
                    }),
                },
            }])
        }
        fn transition_issue(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
        fn assign_issue(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
        fn search_issues(&self, _: &str) -> Result<Vec<JiraIssue>> {
            Ok(Vec::new())
        }
        fn create_issue(&self, req: &CreateJiraIssueRequest) -> Result<JiraIssue> {
            let labels = req
                .fields
                .get("labels")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            Ok(JiraIssue {
                id: "10042".to_owned(),
                key: "FGR-42".to_owned(),
                fields: JiraIssueFields {
                    summary: "Issue".to_owned(),
                    description: None,
                    labels,
                    status: None,
                    assignee: None,
                },
            })
        }
        fn add_issue_labels(&self, issue_id_or_key: &str, labels: &[String]) -> Result<()> {
            self.added_labels
                .lock()
                .unwrap()
                .push((issue_id_or_key.to_owned(), labels.to_vec()));
            Ok(())
        }
        fn update_issue(
            &self,
            _: &str,
            _: &crate::connectors::UpdateJiraIssueRequest,
        ) -> Result<()> {
            bail!("unused")
        }
        fn create_comment(
            &self,
            _: &str,
            _: &serde_json::Value,
        ) -> Result<crate::connectors::JiraComment> {
            bail!("unused")
        }
        fn update_comment(
            &self,
            _: &str,
            _: &str,
            _: &serde_json::Value,
        ) -> Result<Option<crate::connectors::JiraComment>> {
            bail!("unused")
        }
    }

    // 1. Ordering A (GitHub): Issue created with default_create_labels=["forgra"] BEFORE Plan labeling.
    //    Plan auto-labeling still runs, merges ["forgra", "bug"], and pushes delta ["bug"] to GitHub.
    {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
        let mut cfg = ConnectorConfig::default();
        let mut gh = TrackerConnectorConfig::from_github_settings(&crate::github::GitHubSettings {
            enabled: true,
            repo: Some(GitHubRepo::parse("owner/repo").unwrap()),
            claim_on_start: false,
            default_issue_create_labels: vec!["forgra".to_owned()],
            ..Default::default()
        });
        gh.create_for_local_tasks = true;
        cfg.trackers.insert("github".to_owned(), gh);
        save_connector_config(&target, &cfg)?;

        let gh_api = Arc::new(LabelSyncGitHubApi::default());
        let clients = TrackerClaimClients::default().with_github(gh_api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["bug"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "fix bug"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;

        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        let meta = ArtifactStore::open(&target, prepared.task_id)?.read_metadata()?;
        assert_eq!(meta.labels, vec!["forgra", "bug"]);
        let added = gh_api.added_labels.lock().unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].1, 42);
        assert_eq!(added[0].2, vec!["bug"]);
        assert_eq!(
            *gh_api.call_order.lock().unwrap(),
            vec![
                "create_label:bug:d73a4a".to_owned(),
                "add_issue_labels".to_owned(),
            ]
        );
        assert_eq!(
            meta.tracker_source
                .as_ref()
                .unwrap()
                .label_colors
                .get("bug")
                .map(String::as_str),
            Some("#d73a4a")
        );
    }

    // 2. Ordering B (GitHub): Plan labeling finishes FIRST (unlinked), THEN issue creation runs
    //    -> converges to same local + remote labels!
    {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
        let mut cfg = ConnectorConfig::default();
        let mut gh = TrackerConnectorConfig::from_github_settings(&crate::github::GitHubSettings {
            enabled: true,
            repo: Some(GitHubRepo::parse("owner/repo").unwrap()),
            claim_on_start: false,
            default_issue_create_labels: vec!["forgra".to_owned()],
            ..Default::default()
        });
        gh.create_for_local_tasks = true;
        cfg.trackers.insert("github".to_owned(), gh);
        save_connector_config(&target, &cfg)?;

        let gh_api = Arc::new(LabelSyncGitHubApi::default());
        let clients = TrackerClaimClients::default().with_github(gh_api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["bug"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "fix bug"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;
        let meta = ArtifactStore::open(&target, prepared.task_id)?.read_metadata()?;
        assert_eq!(meta.labels, vec!["bug", "forgra"]);
        assert!(
            meta.tracker_source
                .as_ref()
                .unwrap()
                .original_labels
                .contains(&"bug".to_owned())
        );
    }

    // 3. Linear & Jira remote label sync (addedLabelIds / PUT add labels) + non-blocking sync failure.
    {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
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
                default_create_labels: vec!["forgra".to_owned()],
                site_url: None,
                project_key: None,
                sync_jql: None,
                issue_type: None,
                create_fields: std::collections::BTreeMap::new(),
            },
        );
        save_connector_config(&target, &cfg)?;
        let lin_api = Arc::new(LabelSyncLinearApi::default());
        let clients = TrackerClaimClients::default().with_linear(lin_api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["bug"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "fix linear"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;
        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        let updates = lin_api.updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].added_label_ids, vec!["lbl-bug"]);
    }

    {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
        let mut cfg = ConnectorConfig::default();
        cfg.trackers.insert(
            "jira".to_owned(),
            TrackerConnectorConfig {
                enabled: true,
                provider: TrackerProvider::Jira,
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
                team: None,
                team_id: None,
                default_issue_create_labels: Vec::new(),
                default_create_labels: vec!["forgra".to_owned()],
                site_url: Some("https://example.atlassian.net".to_owned()),
                project_key: Some("FGR".to_owned()),
                sync_jql: None,
                issue_type: Some("Task".to_owned()),
                create_fields: std::collections::BTreeMap::new(),
            },
        );
        save_connector_config(&target, &cfg)?;
        let jira_api = Arc::new(LabelSyncJiraApi::default());
        let clients = TrackerClaimClients::default().with_jira(jira_api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["bug"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "fix jira"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;
        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        let added = jira_api.added_labels.lock().unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].0, "FGR-42");
        assert_eq!(added[0].1, vec!["bug"]);
    }

    // 4. Remote label sync failure emits redacted non-blocking warning without failing Plan.
    {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
        let mut cfg = ConnectorConfig::default();
        let mut gh = TrackerConnectorConfig::from_github_settings(&crate::github::GitHubSettings {
            enabled: true,
            repo: Some(GitHubRepo::parse("owner/repo").unwrap()),
            claim_on_start: false,
            default_issue_create_labels: vec!["forgra".to_owned()],
            ..Default::default()
        });
        gh.create_for_local_tasks = true;
        cfg.trackers.insert("github".to_owned(), gh);
        save_connector_config(&target, &cfg)?;

        let gh_api = Arc::new(LabelSyncGitHubApi {
            add_err: Some("forbidden ghp_123456789012345678901234567890123456".to_owned()),
            ..Default::default()
        });
        let clients = TrackerClaimClients::default().with_github(gh_api);
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["bug"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "fix warn"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;
        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        let meta = ArtifactStore::open(&target, prepared.task_id)?.read_metadata()?;
        assert_eq!(meta.labels, vec!["forgra", "bug"]);
        let plan_warnings = &meta.step("plan").unwrap().warnings;
        assert!(
            plan_warnings.iter().any(|w| {
                w.contains("Failed to sync labels")
                    && !w.contains("ghp_123456789012345678901234567890123456")
            }),
            "{plan_warnings:?}"
        );
        let state = load_connector_state(&target, "github")?;
        assert!(
            state
                .warnings
                .iter()
                .any(|w| !w.contains("ghp_123456789012345678901234567890123456"))
        );
    }

    // 5. Locally created task with explicit user --label still skips Plan auto-labeling.
    {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
        let mut cfg = ConnectorConfig::default();
        let mut gh = TrackerConnectorConfig::from_github_settings(&crate::github::GitHubSettings {
            enabled: true,
            repo: Some(GitHubRepo::parse("owner/repo").unwrap()),
            claim_on_start: false,
            default_issue_create_labels: vec!["forgra".to_owned()],
            ..Default::default()
        });
        gh.create_for_local_tasks = true;
        cfg.trackers.insert("github".to_owned(), gh);
        save_connector_config(&target, &cfg)?;

        let gh_api = Arc::new(LabelSyncGitHubApi::default());
        let clients = TrackerClaimClients::default().with_github(gh_api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["bug"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake.clone()).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "user labeled"),
            1,
            TaskOptions::default()
                .with_labels(vec!["chore".to_owned()])
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;
        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        assert!(
            !fake.calls().iter().any(|call| call == "plan_labeling"),
            "user-labeled local task must skip plan_labeling: {:?}",
            fake.calls()
        );
        assert!(gh_api.added_labels.lock().unwrap().is_empty());
    }

    // 6. Descriptions render in {{labels}}, JSON enum stays strictly on local names,
    //    and remote_name maps back accurately (including delta dedupe) across GitHub, Linear, and Jira.
    {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
        let mut cfg = ConnectorConfig::default();
        let mut gh = TrackerConnectorConfig::from_github_settings(&crate::github::GitHubSettings {
            enabled: true,
            repo: Some(GitHubRepo::parse("owner/repo").unwrap()),
            claim_on_start: false,
            default_issue_create_labels: vec!["good first issue".to_owned()],
            ..Default::default()
        });
        gh.create_for_local_tasks = true;
        cfg.trackers.insert("github".to_owned(), gh);
        save_connector_config(&target, &cfg)?;
        crate::runtime_config::tui_document::update_labels(
            &target,
            json!([
                {
                    "name": "area-ui",
                    "color": "#0075ca",
                    "remote_name": "area: ui"
                },
                {
                    "name": "good-first-issue",
                    "color": "#7057ff",
                    "remote_name": "good first issue",
                    "description": "Good for newcomers"
                }
            ]),
        )?;

        let gh_api = Arc::new(LabelSyncGitHubApi::default());
        let clients = TrackerClaimClients::default().with_github(gh_api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(
                    json!({"labels": ["good-first-issue", "area-ui"]}),
                )],
            ),
        ]));
        let runner = fake_builtin_runner(fake.clone()).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "polish ui"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;
        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);

        let labeling_req = fake
            .requests()
            .into_iter()
            .find(|req| req.step_id == "plan_labeling")
            .expect("plan_labeling request captured");
        assert!(
            labeling_req
                .prompt
                .contains("- good-first-issue: Good for newcomers"),
            "{}",
            labeling_req.prompt
        );
        assert!(
            labeling_req.prompt.contains("- area-ui"),
            "{}",
            labeling_req.prompt
        );
        assert_eq!(
            labeling_req.output_schema["properties"]["labels"]["items"]["enum"],
            json!(["area-ui", "good-first-issue"])
        );

        // `good first issue` was already present on the GitHub issue, so only `area: ui` is pushed.
        let added = gh_api.added_labels.lock().unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].2, vec!["area: ui"]);
    }

    // 7. Linear reverse mapping pushes team-scoped label matching remote_name, and Jira pushes remote_name.
    {
        #[derive(Default)]
        struct RemoteNameLinearApi {
            updates: Mutex<Vec<UpdateLinearIssueRequest>>,
        }
        impl LinearApi for RemoteNameLinearApi {
            fn viewer(&self) -> Result<LinearUser> {
                Ok(LinearUser {
                    id: "u-1".to_owned(),
                    name: Some("Alice".to_owned()),
                    email: None,
                })
            }
            fn get_issue(&self, id: &str) -> Result<LinearIssue> {
                Ok(LinearIssue {
                    id: id.to_owned(),
                    identifier: "ENG-9".to_owned(),
                    title: "Issue".to_owned(),
                    description: None,
                    url: Some("https://linear.app/acme/issue/ENG-9".to_owned()),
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
                self.updates.lock().unwrap().push(req.clone());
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
                Ok(vec![
                    LinearIssueLabel {
                        id: "lbl-ws-ui".to_owned(),
                        name: "area: ui".to_owned(),
                        color: None,
                        description: None,
                        is_group: false,
                        team_id: None,
                    },
                    LinearIssueLabel {
                        id: "lbl-team-ui".to_owned(),
                        name: "area: ui".to_owned(),
                        color: None,
                        description: None,
                        is_group: false,
                        team_id: Some("team-1".to_owned()),
                    },
                ])
            }
            fn create_issue(&self, req: &CreateLinearIssueRequest) -> Result<LinearIssue> {
                Ok(LinearIssue {
                    id: "lin-9".to_owned(),
                    identifier: "ENG-9".to_owned(),
                    title: req.title.clone(),
                    description: Some(req.description.clone()),
                    url: Some("https://linear.app/acme/issue/ENG-9".to_owned()),
                    labels: Vec::new(),
                    state: None,
                    assignee: None,
                    team_id: Some("team-1".to_owned()),
                })
            }
            fn create_comment(&self, _: &str, _: &str) -> Result<crate::connectors::LinearComment> {
                bail!("unused")
            }
            fn update_comment(
                &self,
                _: &str,
                _: &str,
            ) -> Result<Option<crate::connectors::LinearComment>> {
                bail!("unused")
            }
        }

        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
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
        save_connector_config(&target, &cfg)?;
        crate::runtime_config::tui_document::update_labels(
            &target,
            json!([{"name": "area-ui", "color": "#0075ca", "remote_name": "area: ui"}]),
        )?;
        let lin_api = Arc::new(RemoteNameLinearApi::default());
        let clients = TrackerClaimClients::default().with_linear(lin_api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["area-ui"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "linear ui"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;
        runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        {
            let updates = lin_api.updates.lock().unwrap();
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].added_label_ids, vec!["lbl-team-ui"]);
        }

        // Jira remote_name push
        let (_temp2, target2) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target2, false)?;
        let mut jira_cfg = ConnectorConfig::default();
        jira_cfg.trackers.insert(
            "jira".to_owned(),
            TrackerConnectorConfig {
                enabled: true,
                provider: TrackerProvider::Jira,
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
                team: None,
                team_id: None,
                default_issue_create_labels: Vec::new(),
                default_create_labels: Vec::new(),
                site_url: Some("https://example.atlassian.net".to_owned()),
                project_key: Some("FGR".to_owned()),
                sync_jql: None,
                issue_type: Some("Task".to_owned()),
                create_fields: Default::default(),
            },
        );
        save_connector_config(&target2, &jira_cfg)?;
        crate::runtime_config::tui_document::update_labels(
            &target2,
            json!([{"name": "team-core", "color": "gray", "remote_name": "team/core"}]),
        )?;
        let jira_api = Arc::new(LabelSyncJiraApi::default());
        let jira_clients = TrackerClaimClients::default().with_jira(jira_api.clone());
        let fake2 = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["team-core"]}))],
            ),
        ]));
        let runner2 = fake_builtin_runner(fake2).with_tracker_clients(jira_clients.clone());
        let prepared2 = runner2.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target2, "jira core"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target2, prepared2.task_id, &jira_clients)?;
        runner2
            .start_prepared(&target2, prepared2.task_id, TaskControl::default())
            .await?;
        let jira_added = jira_api.added_labels.lock().unwrap();
        assert_eq!(jira_added.len(), 1);
        assert_eq!(jira_added[0].1, vec!["team/core"]);
    }

    // 8. Plan auto-labeling sync silently ignores create_label errors (e.g. 403) without warnings.
    {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_classification_enabled(&target, false)?;
        let mut cfg = ConnectorConfig::default();
        let mut gh = TrackerConnectorConfig::from_github_settings(&crate::github::GitHubSettings {
            enabled: true,
            repo: Some(GitHubRepo::parse("owner/repo").unwrap()),
            claim_on_start: false,
            default_issue_create_labels: vec!["forgra".to_owned()],
            ..Default::default()
        });
        gh.create_for_local_tasks = true;
        cfg.trackers.insert("github".to_owned(), gh);
        save_connector_config(&target, &cfg)?;

        let gh_api = Arc::new(LabelSyncGitHubApi {
            create_label_err: Some("HTTP 403 Forbidden".to_owned()),
            ..Default::default()
        });
        let clients = TrackerClaimClients::default().with_github(gh_api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("# Plan".into())]),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": ["bug"]}))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "fix silent create_label error"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;
        let outcome = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(outcome.status, TaskStatus::WaitingForUser);
        let meta = ArtifactStore::open(&target, prepared.task_id)?.read_metadata()?;
        assert_eq!(meta.labels, vec!["forgra", "bug"]);
        assert!(
            meta.step("plan").unwrap().warnings.is_empty(),
            "{:?}",
            meta.step("plan").unwrap().warnings
        );
        let state = load_connector_state(&target, "github")?;
        assert!(state.warnings.is_empty(), "{:?}", state.warnings);
        assert_eq!(
            *gh_api.call_order.lock().unwrap(),
            vec![
                "create_label:bug:d73a4a".to_owned(),
                "add_issue_labels".to_owned(),
            ]
        );
    }

    Ok(())
}

#[tokio::test]
async fn workflow_plan_sync_respects_manual_approval_automatic_replan_and_subtask_isolation()
-> Result<()> {
    use crate::connectors::{
        ConnectorConfig, CreateLinearIssueRequest, LinearApi, LinearComment, LinearIssue,
        LinearIssueLabel, LinearTeam, LinearTeamWorkflowState, LinearUser, TrackerClaimClients,
        TrackerConnectorConfig, TrackerItemSource, TrackerProvider, UpdateLinearIssueRequest,
        create_tracker_issue_for_local_task, save_connector_config,
        sync_approved_plan_to_remote_tracker,
    };
    use crate::harness_config::{
        RefactorMinimum, update_refactor_minimum, update_replan_minimum, update_subtasks_minimum,
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    };

    #[derive(Default)]
    struct RunnerPlanSyncLinearApi {
        updated_issues: Mutex<Vec<UpdateLinearIssueRequest>>,
        created_comments: Mutex<Vec<(String, String)>>,
        updated_comments: Mutex<Vec<(String, String)>>,
        next_comment: AtomicU64,
    }

    impl LinearApi for RunnerPlanSyncLinearApi {
        fn viewer(&self) -> Result<LinearUser> {
            Ok(LinearUser {
                id: "u-1".to_owned(),
                name: Some("Alice".to_owned()),
                email: None,
            })
        }
        fn get_issue(&self, issue_id: &str) -> Result<LinearIssue> {
            Ok(LinearIssue {
                id: issue_id.to_owned(),
                identifier: "ENG-70".to_owned(),
                title: "Issue".to_owned(),
                description: None,
                url: Some("https://linear.app/acme/issue/ENG-70".to_owned()),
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
            self.updated_issues.lock().unwrap().push(req.clone());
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
                id: "lin-70".to_owned(),
                identifier: "ENG-70".to_owned(),
                title: req.title.clone(),
                description: Some(req.description.clone()),
                url: Some("https://linear.app/acme/issue/ENG-70".to_owned()),
                labels: Vec::new(),
                state: None,
                assignee: None,
                team_id: Some("team-1".to_owned()),
            })
        }
        fn create_comment(&self, issue_id: &str, body: &str) -> Result<LinearComment> {
            self.created_comments
                .lock()
                .unwrap()
                .push((issue_id.to_owned(), body.to_owned()));
            let n = self.next_comment.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(LinearComment {
                id: format!("c-{n}"),
                url: Some(format!("https://linear.app/acme/comment/c-{n}")),
            })
        }
        fn update_comment(&self, comment_id: &str, body: &str) -> Result<Option<LinearComment>> {
            self.updated_comments
                .lock()
                .unwrap()
                .push((comment_id.to_owned(), body.to_owned()));
            Ok(Some(LinearComment {
                id: comment_id.to_owned(),
                url: Some(format!("https://linear.app/acme/comment/{comment_id}")),
            }))
        }
    }

    let linear_cfg = || {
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
        cfg
    };

    // 1. Manual Plan mode: WaitingForUser does NOT sync; send-back does NOT sync; approval syncs.
    {
        let (_temp, target) = temp_git_repo();
        save_connector_config(&target, &linear_cfg())?;
        update_replan_minimum(&target, RefactorMinimum::Disabled)?;
        update_refactor_minimum(&target, RefactorMinimum::Disabled)?;
        let api = Arc::new(RunnerPlanSyncLinearApi::default());
        let clients = TrackerClaimClients::default().with_linear(api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "plan".into(),
                vec![
                    FakeAction::text("# Draft Plan V1\n\nNeeds work.".into()),
                    FakeAction::text("# Approved Plan V2\n\nReady to build.".into()),
                ],
            ),
            (
                "plan_difficulty".into(),
                vec![
                    FakeAction::json(json!({
                        "difficulty": 5,
                        "architectural_interactions": 1,
                        "implementation_complexity": 1,
                        "defect_risk": 1,
                        "verification_difficulty": 1,
                        "material_risks": [],
                        "reason": "Touches two modules. Verify integration."
                    })),
                    FakeAction::json(json!({
                        "difficulty": 6,
                        "architectural_interactions": 2,
                        "implementation_complexity": 1,
                        "defect_risk": 1,
                        "verification_difficulty": 1,
                        "material_risks": [],
                        "reason": "Covers revised modules. Verify edge cases."
                    })),
                ],
            ),
            (
                "plan_labeling".into(),
                vec![
                    FakeAction::json(json!({"labels": []})),
                    FakeAction::json(json!({"labels": []})),
                ],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "manual prompt"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Manual)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;

        let waiting1 = runner
            .start_prepared(&target, prepared.task_id, TaskControl::default())
            .await?;
        assert_eq!(waiting1.status, TaskStatus::WaitingForUser);
        assert!(api.updated_issues.lock().unwrap().is_empty());

        // Sending back for revision must not sync either.
        reject_plan_approval(&target, prepared.task_id, "plan", "Clarify step 2")?;
        assert!(
            sync_approved_plan_to_remote_tracker(&target, prepared.task_id, &clients).is_empty()
        );
        assert!(api.updated_issues.lock().unwrap().is_empty());

        let waiting2 = runner.resume(&target, prepared.task_id).await?;
        assert_eq!(waiting2.status, TaskStatus::WaitingForUser);
        assert!(api.updated_issues.lock().unwrap().is_empty());

        // Approving Plan enables sync with V2 title + difficulty + plan.
        accept_plan_approval(&target, prepared.task_id, "plan")?;
        assert!(
            sync_approved_plan_to_remote_tracker(&target, prepared.task_id, &clients).is_empty()
        );
        let updates = api.updated_issues.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].title.as_deref(), Some("Approved Plan V2"));
        let desc = updates[0].description.as_deref().unwrap();
        assert!(desc.contains("## Difficulty\n\nDifficulty: 6/10"));
        assert!(desc.contains("## Plan\n\n# Approved Plan V2"));
    }

    // 2. Automatic Plan + Automatic Replan: remote tracker issue posts comment on Plan,
    //    then edits the exact same comment in-place on Replan with original difficulty preserved.
    {
        let (_temp, target) = temp_git_repo();
        save_connector_config(&target, &linear_cfg())?;
        update_replan_minimum(&target, RefactorMinimum::Low)?;
        update_refactor_minimum(&target, RefactorMinimum::Disabled)?;
        let api = Arc::new(RunnerPlanSyncLinearApi::default());
        let clients = TrackerClaimClients::default().with_linear(api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "plan".into(),
                vec![FakeAction::text("# Auto Plan V1\n\nOriginal steps.".into())],
            ),
            (
                "plan_difficulty".into(),
                vec![FakeAction::json(json!({
                    "difficulty": 7,
                    "architectural_interactions": 2,
                    "implementation_complexity": 2,
                    "defect_risk": 1,
                    "verification_difficulty": 1,
                    "material_risks": [],
                    "reason": "Crosses service boundaries. Add regression tests."
                }))],
            ),
            (
                "replan".into(),
                vec![FakeAction::text(
                    "# Auto Replan V2\n\nHardened steps.".into(),
                )],
            ),
            (
                "implement".into(),
                vec![implementation_edit("auto.txt", "done")],
            ),
            (
                "review".into(),
                vec![FakeAction::json(json!({"blockers": []}))],
            ),
            (
                "git".into(),
                vec![FakeAction::json(commit_message_value("Ship auto plan"))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let remote_source = TrackerItemSource {
            connector_id: Some("linear".to_owned()),
            provider: TrackerProvider::Linear,
            remote_id: "lin-remote-70".to_owned(),
            remote_key: "ENG-70".to_owned(),
            url: "https://linear.app/acme/issue/ENG-70".to_owned(),
            original_labels: Vec::new(),
            labels: Vec::new(),
            label_colors: Default::default(),
            remote_status: None,
            remote_assignees: Vec::new(),
            locally_created: false,
        };
        let outcome = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, "remote issue prompt"),
                1,
                TaskControl::default(),
                TaskOptions::default()
                    .with_automation(TaskAutomationMode::Automatic)
                    .with_tracker_source(remote_source),
            )
            .await?;
        assert!(api.updated_issues.lock().unwrap().is_empty());
        {
            let created = api.created_comments.lock().unwrap();
            assert_eq!(created.len(), 1);
            assert!(created[0].1.contains("## Difficulty\n\nDifficulty: 7/10"));
            assert!(created[0].1.contains("# Auto Plan V1"));
        }
        {
            let edited = api.updated_comments.lock().unwrap();
            assert_eq!(edited.len(), 1);
            assert_eq!(edited[0].0, "c-1");
            assert!(edited[0].1.contains("## Difficulty\n\nDifficulty: 7/10"));
            assert!(edited[0].1.contains("# Auto Replan V2"));
        }
        let persisted = ArtifactStore::open(&target, outcome.task_id)?.read_metadata()?;
        assert_eq!(
            persisted
                .tracker_plan_sync
                .as_ref()
                .map(|s| s.synced_step_id.as_str()),
            Some("replan")
        );
    }

    // 3. Automatic Plan subtask split: parent syncs Difficulty + Plan (without subtask breakdown),
    //    and executing child subtasks makes ZERO tracker API calls.
    {
        let (_temp, target) = temp_git_repo();
        save_connector_config(&target, &linear_cfg())?;
        update_subtasks_minimum(&target, RefactorMinimum::Low)?;
        let api = Arc::new(RunnerPlanSyncLinearApi::default());
        let clients = TrackerClaimClients::default().with_linear(api.clone());
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "plan".into(),
                vec![
                    FakeAction::text("# Parent Split Plan\n\nParent scope only.".into()),
                    FakeAction::text("# Child 1 Plan\n\nChild scope.".into()),
                ],
            ),
            (
                "plan_difficulty".into(),
                vec![
                    FakeAction::json(json!({
                        "difficulty": 8,
                        "architectural_interactions": 2,
                        "implementation_complexity": 2,
                        "defect_risk": 1,
                        "verification_difficulty": 2,
                        "material_risks": [],
                        "reason": "Two deliverables. Split cleanly.",
                        "no_split_reason": null,
                        "subtasks": [
                            {
                                "id": "sub_a",
                                "title": "Secret Subtask Alpha",
                                "scope": "Deliver alpha",
                                "verification": "Test alpha",
                                "complexity": "low",
                                "depends_on": []
                            },
                            {
                                "id": "sub_b",
                                "title": "Secret Subtask Beta",
                                "scope": "Deliver beta",
                                "verification": "Test beta",
                                "complexity": "low",
                                "depends_on": [{"id": "sub_a", "reason": "Needs alpha"}]
                            }
                        ]
                    })),
                    FakeAction::json(json!({
                        "difficulty": 3,
                        "architectural_interactions": 0,
                        "implementation_complexity": 1,
                        "defect_risk": 0,
                        "verification_difficulty": 1,
                        "material_risks": [],
                        "reason": "Single subtask. Simple check."
                    })),
                ],
            ),
            (
                "plan_labeling".into(),
                vec![FakeAction::json(json!({"labels": []}))],
            ),
            (
                "implement".into(),
                vec![implementation_edit("sub_a.txt", "alpha")],
            ),
            (
                "review".into(),
                vec![FakeAction::json(json!({"blockers": []}))],
            ),
            (
                "git".into(),
                vec![FakeAction::json(commit_message_value("Deliver alpha"))],
            ),
        ]));
        let runner = fake_builtin_runner(fake).with_tracker_clients(clients.clone());
        let prepared = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "parent split prompt"),
            1,
            TaskOptions::default()
                .with_automation(TaskAutomationMode::Automatic)
                .with_step_automation_overrides([("plan".into(), StepAutomationMode::Automatic)]),
        )?;
        create_tracker_issue_for_local_task(&target, prepared.task_id, &clients)?;

        let control = TaskControl {
            tui_owned: true,
            ..Default::default()
        };
        runner
            .start_prepared(&target, prepared.task_id, control)
            .await?;

        // Parent synced Difficulty + Plan and omitted subtask breakdown.
        {
            let updates = api.updated_issues.lock().unwrap();
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].title.as_deref(), Some("Parent Split Plan"));
            let desc = updates[0].description.as_deref().unwrap();
            assert!(desc.contains("## Difficulty\n\nDifficulty: 8/10"));
            assert!(desc.contains("## Plan\n\n# Parent Split Plan"));
            assert!(!desc.contains("Secret Subtask Alpha"));
            assert!(!desc.contains("Secret Subtask Beta"));
        }

        // Reconcile & run Child 1: child must make zero tracker calls.
        plan_subtasks::reconcile(&target, prepared.task_id)?;
        let parent_meta = ArtifactStore::open(&target, prepared.task_id)?.read_metadata()?;
        let child_id = parent_meta.subtasks.as_ref().unwrap().children[0].task_id;
        runner
            .start_prepared(
                &target,
                child_id,
                TaskControl {
                    tui_owned: true,
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(api.updated_issues.lock().unwrap().len(), 1);
        assert!(api.created_comments.lock().unwrap().is_empty());
    }

    Ok(())
}
