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
    assert!(plan.transcripts.is_empty(), "no classification transcript");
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
