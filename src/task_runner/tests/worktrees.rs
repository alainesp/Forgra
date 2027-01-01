use super::*;
use crate::artifacts::TaskDeliveryOptions;

#[test]
fn completing_git_role_commit_message_persists_v2_subject() {
    let (_temp, root) = temp_utf8_dir();
    let step = git_tool_step_with_retries().unwrap();
    let mut metadata = TaskMetadata::new("single", root.clone(), None, TaskKind::Workflow, 1);
    metadata.title = "Original prompt title".to_owned();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let output = commit_message_value("Fix task");

    complete_step(&store, &mut metadata, &step, &HarnessOutput::Json(output)).unwrap();

    assert_eq!(metadata.title, "Fix task");
    assert_eq!(store.read_metadata().unwrap().title, "Fix task");
    let artifact: CommitMessage = read_json(store.artifact_path("git")).unwrap();
    assert_eq!(artifact.subject, "Fix task");
}

#[test]
fn claude_difficulty_routing_pins_each_providers_skill_before_mutation() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    write_test_skill(&target, "same");
    let claude = target.join(".claude/skills/same/SKILL.md");
    fs::create_dir_all(claude.parent().unwrap())?;
    fs::write(&claude, "---\nname: same\n---\nClaude only\n")?;
    let config = crate::harness_config::parse_forgra_config(
        r#"{"harness_profiles":{"native":{"harness":"claude"}},
            "roles":{"implement_low":"native"}}"#,
    )?;
    let graph = WorkflowGraph::new(vec![
        markdown_plan_step("plan", HarnessKind::Codex, vec![])?,
        mutating_step::<ImplementationResult>(
            "implement",
            HarnessKind::Codex,
            vec!["plan".into()],
        )?
        .with_harness_role(HarnessRole::WorkflowImplement)
        .with_skill("same"),
    ])?;
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    assert!(reconcile_pinned_skill_sources(
        Some(&target),
        &graph,
        &TaskOptions::default(),
        &config,
        &HarnessCatalog::default(),
        &mut metadata,
        None,
    )?);
    let step = graph.step("implement").unwrap();
    let pin = |kind| request_skill_source(&metadata, step, kind, Some("same")).unwrap();
    assert_eq!(pin(HarnessKind::Claude).path, claude.canonicalize_utf8()?);
    assert_eq!(
        pin(HarnessKind::Codex).path,
        target
            .join(".agents/skills/same/SKILL.md")
            .canonicalize_utf8()?
    );
    assert_eq!(pin(HarnessKind::Muse), pin(HarnessKind::Codex));
    fs::write(&claude, "changed")?;
    assert!(verified_skill_pin(&metadata, step, "same", SkillRoots::Claude).is_err());
    assert!(verified_skill_pin(
        &metadata,
        step,
        "same",
        SkillRoots::Shared
    )?);
    Ok(())
}

#[test]
fn git_tool_codex_skill_is_pinned_on_prepare() {
    let (_temp, target) = temp_git_repo();
    write_test_skill(&target, "source-skill");
    let runner = fake_runner(
        Box::new(GitSkillWorkflow),
        Arc::new(FakeHarnessAdapter::new()),
    );

    let prepared = runner
        .prepare_start_with_options(
            "git_skill_workflow",
            workflow_input(&target, "test"),
            1,
            TaskOptions::default(),
        )
        .unwrap();

    let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let pin = metadata
        .pinned_skill_sources
        .get("git")
        .expect("git tool skill source pin");
    assert_eq!(pin.name, "source-skill");
    assert_eq!(
        pin.path,
        target
            .join(".agents/skills/source-skill/SKILL.md")
            .canonicalize_utf8()
            .unwrap()
    );
    assert!(!metadata.pinned_skill_sources.contains_key("implement"));
    assert!(!metadata.pinned_skill_sources.contains_key("tests"));
}

#[test]
fn pr_ui_preview_git_step_gating() {
    let (_temp, root) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("single", root.clone(), None, TaskKind::Workflow, 1);
    let enabled = crate::task_options::TaskOptions::default();
    let disabled = enabled.clone().with_pr_ui_preview(false);

    // No delivery + no tracker: not PR-targeted.
    assert!(!should_run_pr_ui_preview_in_git_step(&root, &metadata, &enabled).unwrap());
    assert!(!should_run_pr_ui_preview_in_git_step(&root, &metadata, &disabled).unwrap());

    // Explicit PR delivery runs it; disabled option wins.
    metadata.git_delivery = Some(crate::artifacts::TaskDeliveryOptions::pull_request());
    assert!(should_run_pr_ui_preview_in_git_step(&root, &metadata, &enabled).unwrap());
    assert!(!should_run_pr_ui_preview_in_git_step(&root, &metadata, &disabled).unwrap());

    // Current-branch and task-branch (non-PR) deliveries skip it.
    metadata.git_delivery = Some(crate::artifacts::TaskDeliveryOptions::current_branch(true));
    assert!(!should_run_pr_ui_preview_in_git_step(&root, &metadata, &enabled).unwrap());
    metadata.git_delivery = Some(crate::artifacts::TaskDeliveryOptions::task_branch(true));
    assert!(!should_run_pr_ui_preview_in_git_step(&root, &metadata, &enabled).unwrap());

    // Plan subtask children never run it (parent delivers the PR).
    metadata.git_delivery = Some(crate::artifacts::TaskDeliveryOptions::pull_request());
    metadata.parent_subtask = Some(crate::artifacts::TaskParentSubtask {
        workflow: None,
        parent_task_id: Uuid::new_v4(),
        index: 0,
        total: 2,
        title: "child".into(),
        previous_sibling_id: None,
    });
    assert!(!should_run_pr_ui_preview_in_git_step(&root, &metadata, &enabled).unwrap());
}

struct PrUiPreviewGitWorkflow;

impl Workflow for PrUiPreviewGitWorkflow {
    fn id(&self) -> &'static str {
        "pr_ui_preview_git_workflow"
    }

    fn description(&self) -> &'static str {
        "implement -> tests -> git workflow for PR UI preview tests"
    }

    fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
        WorkflowGraph::new(vec![
            Step::harness::<ImplementationResult>(
                "implement",
                HarnessKind::Codex,
                "workflow.ask.ask",
                vec![],
                StepMode::Mutating,
                TEST_STEP_TIMEOUT,
                PermissionPosture::WorkspaceWrite,
            )?,
            Step::tool::<RunTestsResult>(
                "tests",
                ToolSpec::RunTests { commands: vec![] },
                vec!["implement".into()],
                StepMode::ReadOnly,
            )?,
            Step::git_tool(
                "git",
                "tests",
                vec![],
                "workflow.ask.ask",
                vec!["implement".into(), "tests".into()],
                TEST_STEP_TIMEOUT,
            )?,
        ])
    }
}

#[derive(Clone, Copy)]
enum FakePreviewBehavior {
    Success,
    InteractiveQuestion,
}

struct FakeGitAndPreviewAdapter {
    preview_calls: Arc<std::sync::atomic::AtomicUsize>,
    behavior: FakePreviewBehavior,
}

fn tiny_test_png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 128, 255, 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

#[async_trait::async_trait]
impl HarnessAdapter for FakeGitAndPreviewAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        if request.harness_role == Some(HarnessRole::UiPreview) {
            self.preview_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(
                request.timeout,
                Duration::from_secs(crate::ui_preview_runner::PR_UI_PREVIEW_TIMEOUT_SECS)
            );
            let usage = StepUsageMetrics {
                tokens_read: 400,
                tokens_written: 120,
                ..StepUsageMetrics::default()
            };
            let actual = Some(HarnessInvocationActual {
                model: Some("gpt-5.4".into()),
                effort: Some("medium".into()),
                provider: Some("openai".into()),
                ..HarnessInvocationActual::default()
            });
            return match self.behavior {
                FakePreviewBehavior::Success => {
                    let output_dir = request
                        .execution
                        .workspace
                        .extra_writable_roots
                        .first()
                        .expect("output_dir")
                        .clone();
                    fs::write(output_dir.join("after.png"), tiny_test_png())?;
                    Ok(HarnessResponse {
                        stdout: String::new(),
                        stderr: String::new(),
                        final_prompt: None,
                        output: Some(HarnessOutput::Json(json!({
                            "summary": "Added a primary banner.",
                            "changes": [{
                                "title": "Primary banner",
                                "description": "Displays the new banner text.",
                                "sources": [{"path": "banner.txt", "start_line": 1, "end_line": 1}],
                                "before_image": null,
                                "after_image": {
                                    "path": "after.png",
                                    "capture_kind": "screenshot",
                                    "note": "desktop 1280px"
                                }
                            }]
                        }))),
                        usage,
                        request_usage: vec![],
                        user_question: None,
                        actual_invocation: actual,
                    })
                }
                FakePreviewBehavior::InteractiveQuestion => Ok(HarnessResponse {
                    stdout: String::new(),
                    stderr: String::new(),
                    final_prompt: None,
                    output: None,
                    usage,
                    request_usage: vec![],
                    user_question: Some(
                        HarnessUserQuestion {
                            explain: None,
                            question: "Which viewport?".into(),
                            options: vec![],
                            kind: crate::harness_adapters::HarnessQuestionKind::CodexAppServerUserInput,
                            restored_indices: vec![],
                        }
                        .into(),
                    ),
                    actual_invocation: actual,
                }),
            };
        }
        match request.step_id.as_str() {
            "implement" => {
                fs::write(request.cwd.join("banner.txt"), "new banner\n")?;
                Ok(HarnessResponse {
                    stdout: String::new(),
                    stderr: String::new(),
                    final_prompt: None,
                    output: Some(HarnessOutput::Json(json!({
                        "summary": "Added banner",
                        "validation_summary": "ok",
                        "changed_files": ["banner.txt"],
                        "file_line_stats": null,
                        "patch_artifact": null
                    }))),
                    usage: StepUsageMetrics::default(),
                    request_usage: vec![],
                    user_question: None,
                    actual_invocation: None,
                })
            }
            "git" => Ok(HarnessResponse {
                stdout: String::new(),
                stderr: String::new(),
                final_prompt: None,
                output: Some(HarnessOutput::Json(commit_message_value("Add banner"))),
                usage: StepUsageMetrics {
                    tokens_read: 100,
                    tokens_written: 30,
                    ..StepUsageMetrics::default()
                },
                request_usage: vec![],
                user_question: None,
                actual_invocation: Some(HarnessInvocationActual {
                    model: Some("gpt-5.1-codex-mini".into()),
                    provider: Some("openai".into()),
                    ..HarnessInvocationActual::default()
                }),
            }),
            other => anyhow::bail!("unexpected step {other}"),
        }
    }
}

fn pr_preview_runner(
    root: &Utf8Path,
    preview_calls: Arc<std::sync::atomic::AtomicUsize>,
    behavior: FakePreviewBehavior,
) -> TaskRunner {
    let config_dir = root.join(".forgra");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.json"),
        json!({
            "harness_profiles": {
                "git_p": {"harness": "codex", "model": "gpt-5.1-codex-mini"},
                "preview_p": {"harness": "antigravity", "model": "gpt-5.4", "effort": "medium"}
            },
            "roles": {
                "git": "git_p",
                "ui_preview": "preview_p"
            }
        })
        .to_string(),
    )
    .unwrap();
    let registry =
        WorkflowRegistry::new([Box::new(PrUiPreviewGitWorkflow) as Box<dyn Workflow>]).unwrap();
    let adapter = Arc::new(FakeGitAndPreviewAdapter {
        preview_calls,
        behavior,
    });
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    adapters.insert(HarnessKind::Antigravity, adapter);
    TaskRunner::new(registry, adapters)
}

#[tokio::test]
async fn pr_ui_preview_git_step_records_audit_transcript_snapshot_and_reuses_cache() {
    let (_temp, target) = temp_git_repo();
    let preview_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runner = pr_preview_runner(&target, preview_calls.clone(), FakePreviewBehavior::Success);

    let outcome = runner
        .start_controlled_with_options(
            "pr_ui_preview_git_workflow",
            workflow_input(&target, "add banner"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_automation(TaskAutomationMode::Automatic)
                .with_git_delivery(TaskDeliveryOptions::pull_request()),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(
        preview_calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "PR-targeted git step must run ui_preview once"
    );

    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let git_step = metadata.step("git").unwrap();
    // Primary git harness & latest invocation stay Codex (not clobbered by Antigravity ui_preview).
    assert_eq!(git_step.harness, Some(HarnessKind::Codex));
    assert_eq!(
        git_step
            .latest_harness_invocation
            .as_ref()
            .and_then(|inv| inv.actual_model.as_deref()),
        Some("gpt-5.1-codex-mini")
    );
    // Aggregated git usage sums both commit message (100/30) and ui_preview (400/120).
    assert_eq!(git_step.usage.tokens_read, 500);
    assert_eq!(git_step.usage.tokens_written, 150);
    let audits = store.read_harness_invocations("git").unwrap();
    assert_eq!(audits.len(), 2, "{audits:?}");
    assert_eq!(audits[0].step_id, "git");
    assert_eq!(audits[1].step_id, "git_ui_preview");
    assert_eq!(audits[1].role, Some(HarnessRole::UiPreview));
    assert_eq!(audits[1].attempt, 1);

    let git_exec = metadata.latest_step_execution("git").unwrap();
    let ui_ref = git_exec
        .ui_preview
        .as_ref()
        .expect("git execution ui_preview ref");
    assert_eq!(ui_ref.change_count, 1);
    assert!(!ui_ref.cache_hit);
    assert!(ui_ref.warning.is_none());
    assert!(git_exec.transcripts.iter().any(|t| {
        matches!(
            t.request,
            crate::artifacts::TranscriptRequest::UiPreview { .. }
        ) && t.status == crate::artifacts::TranscriptStatus::Completed
    }));
    assert!(
        store
            .root()
            .join(&git_exec.execution_dir)
            .join("ui-preview.md")
            .is_file()
    );
    let (snap_record, snap_images) = crate::ui_preview_store::load_task_ui_preview_snapshot(
        &store.root().join(&ui_ref.snapshot_dir),
    )
    .unwrap();
    assert_eq!(snap_record.id, ui_ref.preview_id);
    assert!(crate::ui_preview_store::preview_images_present(
        &snap_images,
        &snap_record
    ));
    assert!(crate::ui_preview_store::load_preview(&target, ui_ref.preview_id).is_ok());

    // Cross-step cache reuse: prepare a second task and seed a matching cached
    // preview as if `[ Preview UI ]` had already run on its `review` step.
    let prepared = runner
        .prepare_start_with_options(
            "pr_ui_preview_git_workflow",
            workflow_input(&target, "add banner again"),
            1,
            TaskOptions::default()
                .with_automation(TaskAutomationMode::Automatic)
                .with_git_delivery(TaskDeliveryOptions::pull_request()),
        )
        .unwrap();
    let cached_id = Uuid::new_v4();
    let mut seeded = snap_record.clone();
    seeded.id = cached_id;
    seeded.cache_key = format!("seeded-review-{cached_id}");
    seeded.source = crate::ui_preview_store::UiPreviewSourceSpec::TaskStep {
        task_id: prepared.task_id,
        step_id: "review".into(),
        execution_sequence: Some(1),
        title_hint: "review".into(),
    };
    let seeded_images = crate::ui_preview_store::preview_images_dir(&target, cached_id);
    fs::create_dir_all(&seeded_images).unwrap();
    for entry in fs::read_dir(&snap_images).unwrap() {
        let entry = entry.unwrap();
        fs::copy(
            entry.path(),
            seeded_images.join(entry.file_name().to_str().unwrap()),
        )
        .unwrap();
    }
    crate::ui_preview_store::save_preview(&target, &seeded).unwrap();

    let calls_before = preview_calls.load(std::sync::atomic::Ordering::SeqCst);
    let outcome2 = runner
        .resume_controlled(&target, prepared.task_id, TaskControl::default())
        .await
        .unwrap();
    assert_eq!(outcome2.status, TaskStatus::Completed);
    assert_eq!(
        preview_calls.load(std::sync::atomic::Ordering::SeqCst),
        calls_before,
        "identical diff on same task must reuse cached review preview with zero extra calls"
    );
    let store2 = ArtifactStore::open(&target, prepared.task_id).unwrap();
    let meta2 = store2.read_metadata().unwrap();
    let ui_ref2 = meta2
        .latest_step_execution("git")
        .unwrap()
        .ui_preview
        .as_ref()
        .unwrap();
    assert!(ui_ref2.cache_hit);
    assert_eq!(ui_ref2.preview_id, cached_id);
    assert_eq!(
        store2.read_harness_invocations("git").unwrap().len(),
        1,
        "cache hit must not charge a duplicate invocation audit"
    );
}

#[tokio::test]
async fn pr_ui_preview_git_step_warns_non_blocking_on_question_and_skips_when_disabled_or_non_pr() {
    let (_temp, target) = temp_git_repo();
    let preview_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runner = pr_preview_runner(
        &target,
        preview_calls.clone(),
        FakePreviewBehavior::InteractiveQuestion,
    );

    // Interactive question in ui_preview records a non-blocking warning and completes git step.
    let outcome = runner
        .start_controlled_with_options(
            "pr_ui_preview_git_workflow",
            workflow_input(&target, "question case"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_automation(TaskAutomationMode::Automatic)
                .with_git_delivery(TaskDeliveryOptions::pull_request()),
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(preview_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let meta = store.read_metadata().unwrap();
    let git_step = meta.step("git").unwrap();
    assert!(
        git_step
            .warnings
            .iter()
            .any(|w| w.contains("interactive question")),
        "{:?}",
        git_step.warnings
    );
    let git_exec = meta.latest_step_execution("git").unwrap();
    assert!(git_exec.ui_preview.as_ref().unwrap().warning.is_some());
    // Usage from the failed-after-response preview call is still audited.
    assert_eq!(store.read_harness_invocations("git").unwrap().len(), 2);

    // Non-PR delivery (CurrentBranch and TaskBranch) skips ui_preview.
    for delivery in [
        TaskDeliveryOptions::current_branch(true),
        TaskDeliveryOptions::task_branch(true),
    ] {
        let before = preview_calls.load(std::sync::atomic::Ordering::SeqCst);
        let non_pr = runner
            .start_controlled_with_options(
                "pr_ui_preview_git_workflow",
                workflow_input(&target, "non-pr"),
                1,
                TaskControl::default(),
                TaskOptions::default()
                    .with_automation(TaskAutomationMode::Automatic)
                    .with_git_delivery(delivery),
            )
            .await
            .unwrap();
        assert_eq!(non_pr.status, TaskStatus::Completed);
        assert_eq!(
            preview_calls.load(std::sync::atomic::Ordering::SeqCst),
            before,
            "non-PR task must skip git-step ui_preview"
        );
    }

    // Setting `git.pr_ui_preview = false` in `.forgra/tui.json` freezes into TaskOptions and skips.
    fs::write(
        target.join(".forgra").join("tui.json"),
        r#"{"git":{"pr_ui_preview":false}}"#,
    )
    .unwrap();
    let before = preview_calls.load(std::sync::atomic::Ordering::SeqCst);
    let disabled = runner
        .start_controlled_with_options(
            "pr_ui_preview_git_workflow",
            workflow_input(&target, "disabled pr preview"),
            1,
            TaskControl::default(),
            TaskOptions::default()
                .with_automation(TaskAutomationMode::Automatic)
                .with_git_delivery(TaskDeliveryOptions::pull_request()),
        )
        .await
        .unwrap();
    assert_eq!(disabled.status, TaskStatus::Completed);
    assert_eq!(
        preview_calls.load(std::sync::atomic::Ordering::SeqCst),
        before,
        "pr_ui_preview=false must skip git-step ui_preview"
    );
    let disabled_meta = ArtifactStore::open(&target, disabled.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(!disabled_meta.runtime_options.unwrap().pr_ui_preview);
}
