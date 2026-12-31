use super::*;

#[test]
fn render_workflow_review_prompt_uses_plan_and_inspects_worktree_directly() {
    const ACCEPTED_PLAN_SENTINEL: &str = "ACCEPTED_PLAN_SENTINEL";
    const ORIGINAL_GOAL_SENTINEL: &str = "ORIGINAL_GOAL_SENTINEL";
    const IMPLEMENTATION_RESULT_SENTINEL: &str = "IMPLEMENTATION_RESULT_SENTINEL";
    const TESTS_RESULT_SENTINEL: &str = "TESTS_RESULT_SENTINEL";
    const PATCH_SENTINEL: &str = "PATCH_SENTINEL";

    let (_temp, target) = temp_git_repo();
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let implement = mutating_step::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        vec!["plan".into()],
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowImplement);
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        vec!["implement".into()],
        StepMode::ReadOnly,
    )
    .unwrap();
    let review = read_only_step::<ReviewResultV3>(
        "review",
        HarnessKind::FakeCodex,
        vec!["plan".into(), "implement".into(), "tests".into()],
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowReview);
    let graph = WorkflowGraph::new(vec![
        plan.clone(),
        implement.clone(),
        tests.clone(),
        review.clone(),
    ])
    .unwrap();
    let mut metadata = TaskMetadata::new(
        "single",
        target.clone(),
        Some(WorkflowInput {
            user_prompt: ORIGINAL_GOAL_SENTINEL.into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![
        StepTaskMetadata::pending(&plan),
        StepTaskMetadata::pending(&implement),
        StepTaskMetadata::pending(&tests),
        StepTaskMetadata::pending(&review),
    ];
    metadata.set_test_graph(graph.clone());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "Rejected plan draft")
        .unwrap();
    store
        .append_plan_revision("plan", "plan", "Revise the implementation scope")
        .unwrap();
    store
        .write_markdown_artifact(
            "plan",
            &format!("# Approved Plan\n- {ACCEPTED_PLAN_SENTINEL}"),
        )
        .unwrap();
    store
        .write_artifact(
            "implement",
            &json!({
                "changed_files": ["README.md"],
                "summary": "implementation complete",
                "validation_summary": IMPLEMENTATION_RESULT_SENTINEL,
                "file_line_stats": null,
                "patch_artifact": null
            }),
            &implement.output_schema,
        )
        .unwrap();
    store
        .write_artifact(
            "tests",
            &json!({
                "passed": true,
                "summary": TESTS_RESULT_SENTINEL,
                "commands": []
            }),
            &tests.output_schema,
        )
        .unwrap();
    store
        .write_final_patch(
            format!("diff --git a/README.md b/README.md\n{PATCH_SENTINEL}\n").as_bytes(),
        )
        .unwrap();
    store
        .append_step_user_answer(
            "review",
            "Which review scope?",
            json!({"answer": "Use the accepted plan"}),
        )
        .unwrap();

    store
        .write_artifact("review", &json!({"blockers": []}), &review.output_schema)
        .unwrap();
    store
        .append_step_retry_feedback("review", "Check the revised scope again")
        .unwrap();
    let prompt = render_prompt(&review, &graph, &store).unwrap();

    assert_eq!(
        review.required_artifacts,
        ["plan", "implement", "tests"].map(str::to_owned)
    );
    assert!(prompt.starts_with(
        "## Objective\nInspect the isolated worktree and git diff against the approved plan."
    ));
    assert!(prompt.contains("## Original Plan\n# Approved Plan"));
    assert_eq!(prompt.matches(ACCEPTED_PLAN_SENTINEL).count(), 1);
    assert!(!prompt.contains(ORIGINAL_GOAL_SENTINEL));
    assert!(!prompt.contains(IMPLEMENTATION_RESULT_SENTINEL));
    assert!(!prompt.contains(TESTS_RESULT_SENTINEL));
    assert!(!prompt.contains(PATCH_SENTINEL));
    assert!(prompt.contains("User answers to harness questions"));
    assert!(prompt.contains("Use the accepted plan"));
    assert!(prompt.contains("Check the revised scope again"));
    assert!(!prompt.contains("Rejected plan draft"));
    assert!(prompt.contains("Return exactly one JSON object with a `blockers` array."));
    for instruction in [
        "high for data loss, security exposure, or broken core functionality",
        "medium for a meaningful malfunction with limited consequences",
        "low for a minor concrete defect",
        "Lower impact by one level for clearly rare triggering conditions, including severe cases",
        "Low is the minimum",
        "Unknown frequency alone does not lower impact",
        "failure, triggering conditions, consequences",
        "Exclude stylistic preferences and optional improvements",
    ] {
        assert!(prompt.contains(instruction), "{instruction}");
    }
}

#[test]
fn automatic_review_retry_budget_is_per_review_step() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata =
        TaskMetadata::new("review_budget", target.clone(), None, TaskKind::Workflow, 1);
    metadata.set_test_graph(
        WorkflowGraph::new(vec![
            mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
                .unwrap(),
            read_only_step::<ReviewResultV3>(
                "review_a",
                HarnessKind::FakeAntigravity,
                vec!["implement".into()],
            )
            .unwrap(),
            read_only_step::<ReviewResultV3>(
                "review_b",
                HarnessKind::FakeAntigravity,
                vec!["implement".into()],
            )
            .unwrap(),
        ])
        .unwrap(),
    );
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    for review_step in ["review_a", "review_b"] {
        store
            .write_artifact(
                review_step,
                &json!({"blockers": [{"impact":"high","issue":format!("{review_step} found a blocker")}]}),
                &json!({"type": "object"}),
            )
            .unwrap();
    }

    assert!(automatic_review_rework_budget_available(&store, "implement", "review_a", 1).unwrap());
    store
        .append_review_rework_with_automatic("review_a", "implement", "first", true)
        .unwrap();

    assert!(!automatic_review_rework_budget_available(&store, "implement", "review_a", 1).unwrap());
    assert!(automatic_review_rework_budget_available(&store, "implement", "review_b", 1).unwrap());
    store
        .append_review_rework_with_automatic("review_b", "implement", "manual", false)
        .unwrap();
    assert!(automatic_review_rework_budget_available(&store, "implement", "review_b", 1).unwrap());
    store
        .append_review_rework_with_automatic("review_b", "implement", "second", true)
        .unwrap();
    assert!(!automatic_review_rework_budget_available(&store, "implement", "review_b", 1).unwrap());
}

#[test]
fn review_effort_inherited_opencode_survives_resume_and_can_increase() {
    let (_temp, root) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&root);
    let mut meta = store.read_metadata().unwrap();
    let step = meta
        .graph
        .as_ref()
        .unwrap()
        .step("implement")
        .unwrap()
        .clone()
        .with_harness_role(HarnessRole::WorkflowImplement);
    let review = serde_json::from_value(store.read_artifact("review").unwrap()).unwrap();
    let config = crate::harness_config::parse_forgra_config(
        r#"{
            "remembered_opencode":{"implement_medium":{"model":"provider/custom","effort":"low"}}
        }"#,
    )
    .unwrap();
    let catalog = serde_json::from_value(json!({"harnesses":{"opencode":{"models":[
        {"value":"provider/custom","efforts":["low","high"]}
    ]}}}))
    .unwrap();
    let mut options = TaskOptions::with_step_harness_overrides([(
        "implement".into(),
        StepHarnessOverride {
            harness: Some(HarnessKind::OpenCode),
            follow_opencode_role: true,
            ..Default::default()
        },
    )]);
    options.review_rework_effort = crate::harness_config::ReviewReworkEffort::AlwaysHigher;
    meta.runtime_options = Some(serde_json::from_value(json!(options)).unwrap());
    let context =
        review_effort::ReviewEffortContext::new(&meta, "review", &step, &config, &catalog);
    let decision = context.resolve(&review, &[0], None);
    assert_eq!(decision.model.as_deref(), Some("provider/custom"));
    assert_eq!(decision.baseline.as_deref(), Some("low"));
    assert_eq!(decision.requested.as_deref(), Some("high"));
    assert!(decision.increased);
}

#[test]
fn review_effort_opencode_switch_uses_supported_role_effort() -> Result<()> {
    let (_temp, root) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&root);
    let mut meta = store.read_metadata()?;
    let mut steps = meta.graph.as_ref().unwrap().steps().to_vec();
    steps[0].harness_role = Some(HarnessRole::WorkflowImplement);
    meta.set_test_graph(WorkflowGraph::new(steps)?);
    meta.runtime_options
        .get_or_insert_default()
        .review_rework_effort = crate::harness_config::ReviewReworkEffort::Adaptive;
    let review = serde_json::from_value(json!({"blockers":[
        {"impact":"high","issue":"first"}, {"impact":"high","issue":"second"}
    ]}))?;
    let config = crate::harness_config::parse_forgra_config(
        r#"{"remembered_opencode":{"implement_medium":{"model":"provider/custom","effort":"low"}}}"#,
    )?;
    let cold = review_effort::preview(&meta, "review", config.clone(), Default::default()).unwrap();
    let default = |provider| {
        let choice = cold
            .choices
            .iter()
            .find(|c| c.selection.harness == provider && c.default)
            .unwrap();
        cold.context_for(&meta, &choice.selection).unwrap()
    };
    let neon = default(HarnessKind::Antigravity);
    assert_eq!(neon.base.baseline.as_deref(), Some("High"));
    assert_eq!(
        neon.resolve(&review, &[0, 1], None).requested.as_deref(),
        Some("XHigh")
    );
    let preset = default(HarnessKind::OpenCode);
    assert!(preset.levels.is_empty());
    let decision = preset.resolve(&review, &[0, 1], None);
    assert_eq!(decision.requested.as_deref(), Some("low"));
    preset.validate_decision(&decision)?;

    for discovered in [vec![], vec!["provider/custom"]] {
        let catalog = serde_json::from_value(json!({"harnesses":{"opencode":{
            "models":[{"value":"provider/custom"}, {"value":"provider/other"}],
            "discovered_effort_models":discovered
        }}}))?;
        let preview = review_effort::preview(&meta, "review", config.clone(), catalog).unwrap();
        for choice in preview
            .choices
            .iter()
            .filter(|c| c.selection.harness == HarnessKind::OpenCode)
        {
            let context = preview.context_for(&meta, &choice.selection).unwrap();
            assert_eq!(
                context.base.baseline.as_deref(),
                (choice.default && discovered.is_empty()).then_some("low")
            );
        }
    }
    let catalog = serde_json::from_value(json!({"harnesses":{"opencode":{"models":[
        {"value":"provider/custom","efforts":["low","high"]},
        {"value":"provider/other","efforts":["high"]}
    ]}}}))?;
    let preview = review_effort::preview(&meta, "review", config, catalog).unwrap();
    let choice = |default| {
        &preview
            .choices
            .iter()
            .find(|c| c.selection.harness == HarnessKind::OpenCode && c.default == default)
            .unwrap()
            .selection
    };
    let context = preview.context_for(&meta, choice(true)).unwrap();
    let decision = context.resolve(&review, &[0, 1], None);
    assert_eq!(decision.model.as_deref(), Some("provider/custom"));
    assert_eq!(decision.baseline.as_deref(), Some("low"));
    assert_eq!(decision.requested.as_deref(), Some("high"));
    assert_eq!(
        preview
            .context_for(&meta, choice(false))
            .unwrap()
            .base
            .baseline,
        None
    );

    let catalog = serde_json::from_value(json!({"harnesses":{"opencode":{"models":[
        {"value":crate::harness_config::DEFAULT_OPENCODE_MODEL,"efforts":["high","max"]}
    ]}}}))?;
    let preview =
        review_effort::preview(&meta, "review", ForgraConfig::default(), catalog).unwrap();
    let default = preview
        .choices
        .iter()
        .find(|c| c.selection.harness == HarnessKind::OpenCode)
        .unwrap();
    let context = preview.context_for(&meta, &default.selection).unwrap();
    assert_eq!(context.base.baseline.as_deref(), Some("high"));
    Ok(())
}

#[test]
fn review_effort_nested_target_uses_root_profile() {
    let (_temp, root) = temp_git_repo();
    let target = root.join("nested");
    fs::create_dir_all(&target).unwrap();
    crate::harness_config::update_role_profile(&root, HarnessRole::WorkflowImplement, |p| {
        p.effort = Some("low".into());
    })
    .unwrap();
    let store = create_blocked_review_checkpoint(&target);
    let meta = store.read_metadata().unwrap();
    let implement = meta
        .graph
        .as_ref()
        .unwrap()
        .step("implement")
        .unwrap()
        .clone()
        .with_harness_role(HarnessRole::WorkflowImplement);
    let graph = WorkflowGraph::new(vec![implement]).unwrap();
    let review = serde_json::from_value(store.read_artifact("review").unwrap()).unwrap();
    let decision =
        review_effort::snapshot(&meta, &graph, "review", "implement", &review, &[0], None).unwrap();
    assert_eq!(decision.baseline.as_deref(), Some("low"));
}

#[test]
fn review_selection_validates_auto_effort_before_resetting_checkpoint() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);
    let mut meta = store.read_metadata()?;
    meta.step_mut("implement")?.latest_harness_invocation = Some(serde_json::from_value(json!({
        "step_id":"implement", "invocation_index":1, "attempt":1,
        "harness":HarnessKind::Codex, "mode":StepMode::Mutating,
        "status":HarnessInvocationStatus::Completed, "started_at":OffsetDateTime::UNIX_EPOCH,
        "requested_model":"limited", "requested_effort":"high"
    }))?);
    store.replace_metadata(&meta)?;
    crate::harness_catalog::save_tui_model_catalog(
        &target,
        &serde_json::from_value(json!({"harnesses":{"codex":{"models":[
            {"value":"limited","efforts":["low"],"default_effort":"low"}
        ]}}}))?,
    )?;
    let checkpoint = ReviewCheckpoint::new(
        &meta,
        "review",
        serde_json::from_value(store.read_artifact("review")?)?,
    )
    .unwrap();
    let submit = |effort| {
        submit_review_rework(
            &target,
            meta.id,
            "review",
            ReviewSubmission {
                model: None,
                checkpoint: &checkpoint,
                effort,
                selected_indices: &[0],
                feedback: "",
            },
        )
    };
    for effort in [None, Some("high")] {
        let err = submit(effort).unwrap_err();
        assert!(
            err.to_string().contains("Effort high is unavailable"),
            "{err:#}"
        );
    }
    assert!(store.latest_review_rework("implement")?.is_none());
    assert_eq!(store.read_metadata()?.status, TaskStatus::Blocked);
    submit(Some("low"))?;
    Ok(())
}

#[test]
fn review_selection_accepts_full_access_codex_profile_without_trust() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);
    let mut meta = store.read_metadata()?;
    let role = HarnessRole::ImplementMedium;
    let step = meta
        .graph
        .as_ref()
        .unwrap()
        .step("implement")
        .unwrap()
        .clone()
        .with_harness_role(role);
    crate::harness_config::update_role_profile(&target, role, |p| {
        p.approval_policy = Some(ApprovalPolicy::FullAccess);
    })?;
    review_effort::submission_context(&mut meta, "review", &step, None)?;
    meta.runtime_options = Some(TaskOptions::with_role_overrides([(
        role,
        crate::harness_config::default_profile_for_role(role),
    )]));
    review_effort::submission_context(&mut meta, "review", &step, None)?;
    Ok(())
}

#[test]
fn review_selection_requires_valid_skill_pin_before_switching_to_codex() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);
    let mut meta = store.read_metadata()?;
    meta.runtime_options = Some(TaskOptions::with_step_harness_overrides([(
        "implement".into(),
        StepHarnessOverride {
            harness: Some(HarnessKind::Antigravity),
            skill: Some(StepSkillOverride::Skill("source-skill".into())),
            ..Default::default()
        },
    )]));
    store.replace_metadata(&meta)?;
    let checkpoint = ReviewCheckpoint::new(
        &meta,
        "review",
        serde_json::from_value(store.read_artifact("review")?)?,
    )
    .unwrap();
    let submit = || {
        submit_review_rework(
            &target,
            meta.id,
            "review",
            ReviewSubmission {
                model: Some(&crate::task_options::RepairModel {
                    harness: HarnessKind::Codex,
                    model: crate::harness_catalog::codex_fallback_models(None)[0].into(),
                }),
                checkpoint: &checkpoint,
                effort: None,
                selected_indices: &[0],
                feedback: "",
            },
        )
    };
    write_test_skill(&target, "source-skill");
    assert!(submit().unwrap_err().to_string().contains("pinned source"));
    let path = target.join(".agents/skills/source-skill/SKILL.md");
    let pin = PinnedSkillSource::from_skill_file("source-skill".into(), &path)?;
    meta.pinned_skill_sources.insert("implement".into(), pin);
    store.replace_metadata(&meta)?;
    fs::write(&path, "changed")?;
    assert!(submit().unwrap_err().to_string().contains("pinned skill"));
    assert!(store.latest_review_rework("implement")?.is_none());
    assert_eq!(store.read_metadata()?.runtime_options, meta.runtime_options);
    write_test_skill(&target, "source-skill");
    submit()?;
    Ok(())
}

#[test]
fn review_selection_accepts_all_findings_with_clarification() {
    let (_temp, target) = temp_utf8_dir();
    let store = create_blocked_review_checkpoint(&target);
    let metadata = store.read_metadata().unwrap();
    let graph = metadata.graph.as_ref().unwrap();
    let review = serde_json::from_value(store.read_artifact("review").unwrap()).unwrap();
    submit_review_rework(
        &target,
        metadata.id,
        "review",
        ReviewSubmission {
            model: None,
            effort: None,
            checkpoint: &ReviewCheckpoint::new(&metadata, "review", review).unwrap(),
            selected_indices: &[0],
            feedback: "operator note",
        },
    )
    .unwrap();
    store
        .append_step_user_answer("implement", "Which path?", json!({"answer": "Narrow path"}))
        .unwrap();
    let prompt = render_prompt(graph.step("implement").unwrap(), graph, &store).unwrap();
    assert!(prompt.contains("Fix confirmed variants"));
    assert!(prompt.contains("blocked fixture issue"));
    assert!(prompt.contains("operator note"));
    assert!(prompt.contains("Which path?"));
    assert!(prompt.contains("Narrow path"));
}

#[test]
fn review_selection_rejects_stale_or_empty_requests_and_allows_note_only() {
    let (_temp, target) = temp_utf8_dir();
    let store = create_blocked_review_checkpoint(&target);
    let metadata = store.read_metadata().unwrap();
    let graph = metadata.graph.as_ref().unwrap();
    let step = graph.step("review").unwrap();
    let original = store.read_artifact("review").unwrap();
    let artifact = parse_review_artifact(step, original.clone()).unwrap();
    let current = ReviewCheckpoint::new(&metadata, "review", artifact).unwrap();
    let mut stale = current.clone();
    let submit = |checkpoint, selected_indices, feedback| {
        submit_review_rework(
            &target,
            metadata.id,
            "review",
            ReviewSubmission {
                model: None,
                effort: None,
                checkpoint,
                selected_indices,
                feedback,
            },
        )
    };
    stale.question_path = Some("old".into());
    assert!(submit(&stale, &[0], "").is_err());
    let mut stale = current.clone();
    stale.artifact = parse_review_artifact(
        step,
        json!({"blockers": [{"impact":"high","issue":"different"}]}),
    )
    .unwrap();
    assert!(submit(&stale, &[0], "").is_err());
    assert!(submit(&current, &[0, 0], "").is_err());
    assert!(submit(&current, &[1], "note").is_err());
    assert!(submit(&current, &[], "  ").is_err());
    assert!(store.latest_review_rework("implement").unwrap().is_none());
    submit(&current, &[], "  note only ").unwrap();
    let record = store.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(record.review, original);
    assert_eq!(record.feedback, "note only");
    assert_eq!(record.selected_indices, Some(vec![]));
    let prompt = render_prompt(graph.step("implement").unwrap(), graph, &store).unwrap();
    assert!(prompt.contains("note only"));
    assert!(prompt.contains("Limit edits to the supplied feedback"));
    assert!(!prompt.contains("Fix confirmed variants"));
    assert!(!prompt.contains("blocked fixture issue"));
}

#[test]
fn review_prompt_spaces_only_the_boundaries_between_findings() {
    let review: ReviewResultV3 = serde_json::from_value(json!({"blockers": [
        {"impact": "low", "issue": "Third."},
        {"impact": "high", "issue": "First.\n  Details."},
        {"impact": "medium", "issue": "Second."}
    ]}))
    .unwrap();
    let expected = "[HIGH] First.\n  Details.\n\n[MEDIUM] Second.\n\n[LOW] Third.";
    let automatic = review_rework_feedback(&review);
    assert_eq!(compact_review_feedback(&review, &automatic), expected);
    assert_eq!(
        compact_review_feedback(&review, "> Second.\nOperator note\n\nMore."),
        format!("{expected}\nOperator note\n\nMore.")
    );
}

#[test]
fn review_minimum_queued_launch_uses_target_repository() {
    use crate::harness_config::{RefactorMinimum, update_subtasks_minimum};
    let (_workspace, base) = temp_git_repo();
    let (_repo, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&base, ReviewMinimum::Low).unwrap();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::High).unwrap();
    update_subtasks_minimum(&base, RefactorMinimum::Low).unwrap();
    update_subtasks_minimum(&target, RefactorMinimum::Medium).unwrap();
    let mode = crate::harness_config::ReviewReworkEffort::AlwaysHigher;
    crate::harness_config::update_review_effort(&target, mode).unwrap();
    use crate::harness_config::{AutoReviewReworks, update_auto_review_reworks};
    update_auto_review_reworks(&target, AutoReviewReworks::ALL[3]).unwrap();
    let (task, manifest) = crate::launch_manifest::prepare_triggered_workflow_launch(
        &base,
        "plan_implement_review",
        workflow_input(&target, "review changes"),
        1,
        TaskOptions::default(),
    )
    .unwrap();
    update_auto_review_reworks(&target, AutoReviewReworks::ALL[0]).unwrap();
    update_subtasks_minimum(&target, RefactorMinimum::Disabled).unwrap();
    assert_eq!(
        manifest
            .workflow_options()
            .unwrap()
            .max_auto_reworks
            .count(),
        3
    );
    assert_eq!(
        manifest.workflow_options().unwrap().subtasks_minimum,
        RefactorMinimum::Medium
    );
    let persisted = crate::launch_manifest::read_tui_launch_manifest(&task.task_dir).unwrap();
    assert_eq!(
        persisted.workflow_options().unwrap().subtasks_minimum,
        RefactorMinimum::Medium
    );
    let manifest = manifest.with_prepared_minimum(&base, task.task_id).unwrap();
    assert_eq!(
        manifest.workflow_options().unwrap().subtasks_minimum,
        RefactorMinimum::Medium
    );
    assert_eq!(
        manifest
            .workflow_options()
            .unwrap()
            .max_auto_reworks
            .count(),
        3
    );
    assert_eq!(
        manifest.workflow_options().unwrap().review_rework_effort,
        mode
    );
    assert_eq!(
        manifest.workflow_options().unwrap().review_minimum,
        ReviewMinimum::High
    );
    let store = ArtifactStore::open(&base, task.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(review_minimum(&metadata), ReviewMinimum::High);
    assert_eq!(
        metadata.runtime_options.unwrap().subtasks_minimum,
        RefactorMinimum::Medium
    );
}

#[test]
fn subtasks_minimum_preparation_freezes_missing_default_and_explicit_threshold() {
    use crate::harness_config::{RefactorMinimum, update_subtasks_minimum};

    // A project with no saved subtasks threshold freezes Disabled into a
    // new task prepared for its target repository.
    let (_workspace, base) = temp_git_repo();
    let (_repo, target) = temp_git_repo();
    let (task, manifest) = crate::launch_manifest::prepare_triggered_workflow_launch(
        &base,
        "plan_implement_review",
        workflow_input(&target, "split changes"),
        1,
        TaskOptions::default(),
    )
    .unwrap();
    assert_eq!(
        manifest.workflow_options().unwrap().subtasks_minimum,
        RefactorMinimum::Disabled
    );
    let store = ArtifactStore::open(&base, task.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata.runtime_options.unwrap().subtasks_minimum,
        RefactorMinimum::Disabled
    );

    // An explicitly configured threshold remains frozen as configured even
    // after the project setting changes.
    update_subtasks_minimum(&target, RefactorMinimum::XHigh).unwrap();
    let (task, manifest) = crate::launch_manifest::prepare_triggered_workflow_launch(
        &base,
        "plan_implement_review",
        workflow_input(&target, "split more changes"),
        1,
        TaskOptions::default(),
    )
    .unwrap();
    assert_eq!(
        manifest.workflow_options().unwrap().subtasks_minimum,
        RefactorMinimum::XHigh
    );
    update_subtasks_minimum(&target, RefactorMinimum::Low).unwrap();
    let store = ArtifactStore::open(&base, task.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata.runtime_options.unwrap().subtasks_minimum,
        RefactorMinimum::XHigh
    );
}

#[test]
fn classification_preparation_freezes_target_setting() {
    let (_workspace, base) = temp_git_repo();
    let (_repo, target) = temp_git_repo();
    crate::harness_config::update_classification_enabled(&target, false).unwrap();
    let (task, manifest) = crate::launch_manifest::prepare_triggered_workflow_launch(
        &base,
        "plan_implement_review",
        workflow_input(&target, "classification disabled"),
        1,
        TaskOptions::default(),
    )
    .unwrap();
    assert!(
        !manifest
            .workflow_options()
            .unwrap()
            .plan_classification_enabled
    );
    let persisted = crate::launch_manifest::read_tui_launch_manifest(&task.task_dir).unwrap();
    assert!(
        !persisted
            .workflow_options()
            .unwrap()
            .plan_classification_enabled
    );
    // Later Settings edits do not alter an already-prepared task or manifest.
    crate::harness_config::update_classification_enabled(&target, true).unwrap();
    let store = ArtifactStore::open(&base, task.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert!(
        !metadata
            .runtime_options
            .as_ref()
            .unwrap()
            .plan_classification_enabled
    );
    let manifest = manifest.with_prepared_minimum(&base, task.task_id).unwrap();
    assert!(
        !manifest
            .workflow_options()
            .unwrap()
            .plan_classification_enabled
    );

    // A project without the setting freezes enabled by default.
    let (_plain_workspace, plain_base) = temp_git_repo();
    let (_plain_repo, plain_target) = temp_git_repo();
    let (task, manifest) = crate::launch_manifest::prepare_triggered_workflow_launch(
        &plain_base,
        "plan_implement_review",
        workflow_input(&plain_target, "classification default"),
        1,
        TaskOptions::default(),
    )
    .unwrap();
    assert!(
        manifest
            .workflow_options()
            .unwrap()
            .plan_classification_enabled
    );
    let store = ArtifactStore::open(&plain_base, task.task_id).unwrap();
    assert!(
        store
            .read_metadata()
            .unwrap()
            .runtime_options
            .unwrap()
            .plan_classification_enabled
    );
}

#[test]
fn review_minimum_matrix_and_legacy_options() {
    use ReviewImpact::*;
    for (minimum, expected) in [
        (ReviewMinimum::Low, [true, true, true]),
        (ReviewMinimum::Medium, [false, true, true]),
        (ReviewMinimum::High, [false, false, true]),
        (ReviewMinimum::Disabled, [false, false, false]),
    ] {
        for (impact, blocks) in [Low, Medium, High].into_iter().zip(expected) {
            assert_eq!(impact.qualifies(minimum), blocks);
        }
    }
    let mut saved = serde_json::to_value(TaskOptions::default()).unwrap();
    assert_eq!(saved["review_minimum"], "medium");
    saved.as_object_mut().unwrap().remove("review_minimum");
    assert_eq!(
        serde_json::from_value::<TaskOptions>(saved)
            .unwrap()
            .review_minimum,
        ReviewMinimum::Low
    );
    assert_eq!(
        serde_json::to_value(ReviewMinimum::Disabled).unwrap(),
        json!("disabled")
    );
    assert_eq!(
        serde_json::from_value::<ReviewMinimum>(json!("disabled")).unwrap(),
        ReviewMinimum::Disabled
    );
    assert!(
        serde_json::from_value::<ReviewImpact>(json!("disabled")).is_err(),
        "Disabled must not be a finding impact"
    );
    assert!(
        serde_json::from_value::<ReviewResultV3>(json!({
            "blockers": [{"impact": "disabled", "issue": "not a valid finding"}]
        }))
        .is_err()
    );
    for invalid in [
        json!(["high"]),
        json!({"minimum_impact":{"high":null}}),
        json!({"rework_effort":"Adaptive"}),
        json!({"rework_effort":null}),
        json!({"rework_effort":{"adaptive":null}}),
        json!({"minimum_impact":"High"}),
        json!({"minimum_impact":null}),
        json!({"extra":true}),
    ] {
        assert!(
            crate::harness_config::parse_forgra_config(&json!({"review":invalid}).to_string())
                .is_err()
        );
    }
    assert!(
        crate::harness_config::parse_forgra_config(
            r#"{"review":{"minimum_impact":"low","minimum_impact":"high"}}"#
        )
        .is_err()
    );
    assert_eq!(
        crate::harness_config::parse_forgra_config(r#"{"review":{"minimum_impact":"disabled"}}"#)
            .unwrap()
            .review
            .minimum_impact,
        ReviewMinimum::Disabled
    );
}

#[test]
fn gate_uses_blockers_for_current_reviews() {
    let step =
        read_only_step::<ReviewResultV3>("review", HarnessKind::FakeCodex, Vec::new()).unwrap();
    assert!(
        gate_artifact_passed(ReviewMinimum::Low, Some(&step), json!({"blockers": []})).unwrap()
    );
    assert!(
        !gate_artifact_passed(
            ReviewMinimum::Low,
            Some(&step),
            json!({"blockers": [{"impact":"high","issue":"Unhandled empty input"}]})
        )
        .unwrap()
    );
    assert!(
        gate_artifact_passed(ReviewMinimum::Low, Some(&step), json!({"verdict": "pass"})).is_err()
    );
}

#[test]
fn review_contract_v3_requires_ratings_and_distinct_issues() {
    let step = read_only_step::<ReviewResultV3>("review", HarnessKind::FakeCodex, vec![]).unwrap();
    let validate = |value: Value| {
        validate_json(&value, &step.output_schema)?;
        parse_review_artifact(&step, value)
    };
    assert!(
        !validate(json!({"blockers": []}))
            .unwrap()
            .is_blocking(ReviewMinimum::Low)
    );
    assert!(
        gate_artifact_passed(ReviewMinimum::Low, Some(&step), json!({"blockers": []})).unwrap()
    );
    for impact in ["high", "medium", "low"] {
        let value = json!({"blockers": [{"impact": impact, "issue": "Failure"}]});
        assert!(
            validate(value.clone())
                .unwrap()
                .is_blocking(ReviewMinimum::Low)
        );
        assert!(!gate_artifact_passed(ReviewMinimum::Low, Some(&step), value).unwrap());
    }
    let mut limit: Vec<_> = (1..=20)
        .map(|i| json!({"impact": "low", "issue": format!("Failure {i}")}))
        .collect();
    validate(json!({"blockers": limit})).unwrap();
    limit.push(json!({"impact": "high", "issue": "Failure 21"}));
    for invalid in [
        json!({"blockers": limit}),
        json!({"blockers": ["plain text"]}),
        json!({"blockers": [{"issue": "Failure"}]}),
        json!({"blockers": [{"impact": "HIGH", "issue": "Failure"}]}),
        json!({"blockers": [{"impact": "info", "issue": "Failure"}]}),
        json!({"blockers": [{"impact": "low", "issue": "  "}]}),
        json!({"blockers": [
            {"impact": "low", "issue": "One issue"},
            {"impact": "high", "issue": " ONE  issue "}
        ]}),
    ] {
        assert!(validate(invalid.clone()).is_err(), "{invalid}");
    }
}
