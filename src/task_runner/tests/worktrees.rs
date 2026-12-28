use super::*;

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
    use crate::claude_trust::{Action, Scope, update};
    let (_temp, target) = temp_git_repo();
    write_test_skill(&target, "same");
    let claude = target.join(".claude/skills/same/SKILL.md");
    fs::create_dir_all(claude.parent().unwrap())?;
    fs::write(&claude, "---\nname: same\n---\nClaude only\n")?;
    update(&target, Action::Grant, Some(Scope::Repository))?;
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
