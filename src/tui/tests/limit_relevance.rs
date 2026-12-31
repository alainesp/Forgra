use super::*;

fn write_role_config(root: &Utf8Path, overrides: &[(&str, &str)], enabled: &[&str], extra: &str) {
    let roles = crate::harness_config::HARNESS_ROLE_INFOS
        .iter()
        .map(|info| {
            let profile = overrides
                .iter()
                .find(|(id, _)| *id == info.id)
                .map(|(_, profile)| *profile)
                .unwrap_or("cx");
            format!(r#""{}":"{profile}""#, info.id)
        })
        .collect::<Vec<_>>()
        .join(",");
    let enabled_json = if enabled.is_empty() {
        String::new()
    } else {
        let list = enabled
            .iter()
            .map(|harness| format!(r#""{harness}""#))
            .collect::<Vec<_>>()
            .join(",");
        format!(r#""harnesses": {{"enabled": [{list}]}},"#)
    };
    write_forgra_config(
        root,
        &format!(
            r#"{{
                {enabled_json}
                "harness_profiles": {{
                    "cx": {{"harness": "codex"}},
                    "cl": {{"harness": "claude"}},
                    "oc": {{"harness": "opencode", "model": "opencode/fixture-model"}},
                    "cp": {{"harness": "copilot"}}
                }},
                "roles": {{{roles}}}
                {extra}
            }}"#
        ),
    );
}

fn role_app(root: Utf8PathBuf, overrides: &[(&str, &str)]) -> TuiApp {
    write_role_config(&root, overrides, &[], "");
    test_app(root)
}

fn footer_text(app: &mut TuiApp) -> String {
    let text = render_to_text(app, 180, 16);
    text.lines().last().unwrap_or_default().to_owned()
}

fn workflow_task(root: &Utf8Path, status: TaskStatus) -> RecentTask {
    let graph = task_title_test_graph(root);
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "relevance task".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = status;
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    metadata.set_test_graph(graph);
    RecentTask {
        metadata,
        task_dir: root.to_path_buf(),
    }
}

fn select_interactive(app: &mut TuiApp, harness: InteractiveHarness) {
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = harness;
}

#[test]
fn configured_enabled_or_catalogued_copilot_does_not_count() {
    let (_temp, root) = temp_root();
    write_role_config(&root, &[], &["copilot"], "");
    let mut app = test_app(root);
    app.model_catalog
        .harnesses
        .entry(HarnessKind::Copilot)
        .or_default()
        .models
        .push(HarnessModel {
            value: "gpt-4.1".to_owned(),
            display: None,
            is_default: true,
            context_window_tokens: None,
            input_modalities: None,
            efforts: Vec::new(),
            default_effort: None,
            codex_fast: CodexFastCapability::Unknown,
            codex_ultrafast: CodexFastCapability::Unknown,
        });
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.copilot);
    assert!(!app.limit_relevance.provider_relevant(HarnessKind::Copilot));
    assert!(!footer_text(&mut app).contains("Copilot"));
}

#[test]
fn configured_default_roles_alone_do_not_keep_claude_or_opencode_relevant() {
    for (profile, harness) in [("cl", HarnessKind::Claude), ("oc", HarnessKind::OpenCode)] {
        let (_temp, root) = temp_root();
        // The Explain role is not part of the selected workflow diagram.
        let mut app = role_app(root, &[("explain", profile)]);
        app.sync_limit_relevance();
        assert!(
            !app.limit_relevance.provider_relevant(harness),
            "{harness:?} relevant from configured role alone"
        );
        assert!(!app.limit_relevance.claude && !app.limit_relevance.opencode);
    }
}

#[test]
fn copilot_in_effective_workflow_counts_until_removed() {
    let (_temp, root) = temp_root();
    let overrides: Vec<(&str, &str)> = crate::harness_config::HARNESS_ROLE_INFOS
        .iter()
        .map(|info| (info.id, "cp"))
        .collect();
    let mut app = role_app(root, &overrides);
    app.sync_limit_relevance();
    assert!(app.limit_relevance.copilot);
    assert!(footer_text(&mut app).contains("Copilot"));

    // Folding or a narrow terminal must not change relevance: only the
    // effective workflow choices count, not the visible pixels.
    let _ = render_to_text(&mut app, 40, 16);
    app.sync_limit_relevance();
    assert!(app.limit_relevance.copilot);

    for role in crate::harness_config::HARNESS_ROLE_INFOS
        .iter()
        .map(|info| info.role)
    {
        app.forgra_config.roles.insert(role, "cx".to_owned());
    }
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.copilot);
    assert!(!footer_text(&mut app).contains("Copilot"));
}

#[test]
fn disabled_review_step_does_not_count_from_composer() {
    let (_temp, root) = temp_root();
    write_role_config(
        &root,
        &[
            ("review_xhigh", "cl"),
            ("review_high", "cl"),
            ("review_medium", "cl"),
            ("review_low", "cl"),
        ],
        &[],
        r#","review": {"minimum_impact": "disabled"}"#,
    );
    let mut app = test_app(root);
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.claude);
    assert!(!app.limit_relevance.provider_relevant(HarnessKind::Claude));
}

#[test]
fn conditional_replan_and_refactor_count_only_in_running_tasks() {
    let (_temp, root) = temp_root();
    let mut app = role_app(root.clone(), &[("replan", "cp"), ("refactor", "cp")]);
    app.sync_limit_relevance();
    assert!(
        !app.limit_relevance.copilot,
        "conditional steps must not count from the composer alone"
    );

    let mut task = workflow_task(&root, TaskStatus::Running);
    app.recent_tasks = vec![task.clone()];
    app.sync_limit_relevance();
    assert!(
        app.limit_relevance.copilot,
        "running task graph includes Replan/Refactor"
    );

    let steps = task.metadata.steps.clone();
    task.metadata
        .steps
        .retain(|step| !matches!(step.id.as_str(), "replan" | "refactor"));
    app.recent_tasks = vec![task.clone()];
    app.sync_limit_relevance();
    assert!(
        !app.limit_relevance.copilot,
        "conditional steps count only while the task graph includes them"
    );

    task.metadata.steps = steps;
    task.metadata.status = TaskStatus::Completed;
    app.recent_tasks = vec![task];
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.copilot);
}

#[test]
fn running_task_steps_count_until_the_task_stops() {
    let (_temp, root) = temp_root();
    let overrides: Vec<(&str, &str)> = crate::harness_config::HARNESS_ROLE_INFOS
        .iter()
        .map(|info| (info.id, "cp"))
        .collect();
    let mut app = role_app(root.clone(), &overrides);
    // Isolate the task source: the selected chat contributes only Codex.
    select_interactive(&mut app, InteractiveHarness::Codex);

    let mut task = workflow_task(&root, TaskStatus::Running);
    app.recent_tasks = vec![task.clone()];
    app.sync_limit_relevance();
    assert!(app.limit_relevance.copilot, "running task steps");

    // Completed steps still count while the task executes.
    for step in &mut app.recent_tasks[0].metadata.steps {
        if step.id == "implement" {
            step.status = StepStatus::Completed;
        }
    }
    app.sync_limit_relevance();
    assert!(
        app.limit_relevance.copilot,
        "completed step of running task"
    );

    for status in [
        TaskStatus::Queued,
        TaskStatus::WaitingForUser,
        TaskStatus::WaitingForDependencies,
        TaskStatus::Blocked,
        TaskStatus::Stopped,
        TaskStatus::Failed,
        TaskStatus::Completed,
    ] {
        app.recent_tasks[0].metadata.status = status;
        app.sync_limit_relevance();
        assert!(
            !app.limit_relevance.copilot,
            "{status:?} task must contribute nothing"
        );
    }
    task.metadata.status = TaskStatus::Running;
    app.recent_tasks = vec![task];
    app.sync_limit_relevance();
    assert!(app.limit_relevance.copilot);
}

#[test]
fn running_task_without_open_tab_counts_but_exited_worker_does_not() {
    let (_temp, root) = temp_root();
    let overrides: Vec<(&str, &str)> = crate::harness_config::HARNESS_ROLE_INFOS
        .iter()
        .map(|info| (info.id, "cp"))
        .collect();
    let mut app = role_app(root.clone(), &overrides);
    select_interactive(&mut app, InteractiveHarness::Codex);

    let task = workflow_task(&root, TaskStatus::Running);
    app.recent_tasks = vec![task.clone()];
    let key = insert_scheduler_task(
        &mut app,
        &task,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.sync_limit_relevance();
    assert!(app.limit_relevance.copilot, "live worker, tab closed");

    // The snapshot still says Running, but the worker has exited.
    app.active_tasks.get_mut(&key).unwrap().worker_exited = true;
    app.sync_limit_relevance();
    assert!(
        !app.limit_relevance.copilot,
        "stale snapshot resurrects nothing"
    );
}

#[test]
fn completed_plan_step_keeps_its_provider_while_the_task_runs() {
    let (_temp, root) = temp_root();
    let mut app = role_app(root.clone(), &[("plan", "cp")]);
    select_interactive(&mut app, InteractiveHarness::Codex);
    let mut task = workflow_task(&root, TaskStatus::Running);
    for step in &mut task.metadata.steps {
        if step.id == "plan" {
            step.status = StepStatus::Completed;
        }
    }
    app.recent_tasks = vec![task];
    app.sync_limit_relevance();
    assert!(
        app.limit_relevance.provider_relevant(HarnessKind::Copilot),
        "completed steps keep their provider until the task stops"
    );
}

#[test]
fn pending_finish_suppresses_a_stale_running_snapshot() {
    let (_temp, root) = temp_root();
    let overrides: Vec<(&str, &str)> = crate::harness_config::HARNESS_ROLE_INFOS
        .iter()
        .map(|info| (info.id, "cp"))
        .collect();
    let mut app = role_app(root.clone(), &overrides);
    select_interactive(&mut app, InteractiveHarness::Codex);
    let task = workflow_task(&root, TaskStatus::Running);
    let task_id = task.metadata.id;
    app.recent_tasks = vec![task];
    app.pending_finishes.push(super::super::app::PendingFinish {
        task_id,
        status: Some(TaskStatus::Completed),
        suppress_step_failure_dialog: false,
    });
    app.sync_limit_relevance();
    assert!(
        !app.limit_relevance.copilot,
        "the live finish event overrides a stale Running snapshot"
    );
}

#[test]
fn disabled_plan_classification_narrows_composer_quota_models() {
    let (_temp, root) = temp_root();
    write_role_config(
        &root,
        &[
            ("classification", "cl"),
            ("implement_xhigh", "cx"),
            ("implement_high", "cl"),
            ("implement_medium", "cl"),
            ("implement_low", "cl"),
            ("review_xhigh", "cx"),
            ("review_high", "cl"),
            ("review_medium", "cl"),
            ("review_low", "cl"),
        ],
        &[],
        r#","classification":{"enabled":false}"#,
    );
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Workflow;
    app.composer.workflow_id = "plan_implement_review".into();
    app.sync_limit_relevance();
    assert!(
        app.limit_relevance.provider_relevant(HarnessKind::Codex),
        "the 9–10 fallback remains relevant"
    );
    assert!(
        !app.limit_relevance.provider_relevant(HarnessKind::Claude),
        "unreachable tiers and Classification must be excluded"
    );
    assert!(!app.limit_relevance.claude);

    app.forgra_config.classification.enabled = true;
    app.sync_limit_relevance();
    assert!(
        app.limit_relevance.provider_relevant(HarnessKind::Claude),
        "all four tiers and Classification count when enabled"
    );
}

#[test]
fn skipped_task_steps_do_not_count() {
    let (_temp, root) = temp_root();
    let mut app = role_app(
        root.clone(),
        &[
            ("implement_xhigh", "cp"),
            ("implement_high", "cp"),
            ("implement_medium", "cp"),
            ("implement_low", "cp"),
            ("implement", "cp"),
        ],
    );
    select_interactive(&mut app, InteractiveHarness::Codex);
    let mut task = workflow_task(&root, TaskStatus::Running);
    for step in &mut task.metadata.steps {
        if step.id == "implement" {
            step.status = StepStatus::Skipped;
        }
    }
    app.recent_tasks = vec![task];
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.copilot);
}

#[test]
fn selected_chat_counts_idle_and_background_running_turns_count() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_interactive(&mut app, InteractiveHarness::Copilot);
    app.sync_limit_relevance();
    assert!(
        app.limit_relevance.copilot,
        "selected chat counts even idle"
    );

    // The composer now selects Codex; only live chat turns add Copilot.
    select_interactive(&mut app, InteractiveHarness::Codex);
    let mut chat = InteractiveSessionRecord::new(
        InteractiveHarness::Copilot,
        "Chat".into(),
        root.clone(),
        None,
        vec![],
        vec![],
        1,
    );
    let turn = chat.push_running_turn(Some("gpt-5".into()), None);
    chat.mark_turn_terminal(Some(turn), InteractiveSessionTurnStatus::Completed);
    chat.status = InteractiveSessionStatus::Completed;
    app.interactive_sessions.push(chat);
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.copilot, "idle background session");

    // A background turn that has started but not yet received its first
    // provider event remains pending while the session is running.
    let mut pending_chat = InteractiveSessionRecord::new(
        InteractiveHarness::Copilot,
        "Pending chat".into(),
        root,
        None,
        vec![],
        vec![],
        99,
    );
    pending_chat.live_tab_id = None;
    pending_chat.push_pending_turn(Some("gpt-5".into()), None);
    app.interactive_sessions.push(pending_chat);
    app.sync_limit_relevance();
    assert!(
        app.limit_relevance.copilot,
        "started background turn awaiting provider events"
    );
    app.interactive_sessions[1].mark_turn_terminal(Some(0), InteractiveSessionTurnStatus::Killed);
    app.interactive_sessions[1].status = InteractiveSessionStatus::Completed;
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.copilot, "finished background turn");

    app.interactive_sessions[0].push_running_turn(Some("gpt-5".into()), None);
    app.sync_limit_relevance();
    assert!(app.limit_relevance.copilot, "background running turn");
}

#[test]
fn relevant_providers_show_loading_or_unavailable_states() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_interactive(&mut app, InteractiveHarness::OpenCode);
    app.composer
        .targets
        .entry(InteractiveHarness::OpenCode)
        .or_default()
        .model = Some("opencode/fixture-model".into());
    app.sync_limit_relevance();
    assert!(app.limit_relevance.opencode);
    assert!(footer_text(&mut app).contains("OpenCode loading"));

    let mut app = test_app(root);
    select_interactive(&mut app, InteractiveHarness::Claude);
    app.sync_limit_relevance();
    assert!(app.limit_relevance.claude);
    assert!(footer_text(&mut app).contains("Claude loading"));
}

#[test]
fn losing_relevance_hides_copilot_even_with_a_cached_sample() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_interactive(&mut app, InteractiveHarness::Copilot);
    app.copilot_limits.set_state_for_test(
        Some("Premium requests remaining 3 / 10".into()),
        false,
        false,
        false,
    );
    app.sync_limit_relevance();
    assert!(footer_text(&mut app).contains("Premium requests remaining"));

    select_interactive(&mut app, InteractiveHarness::Codex);
    app.sync_limit_relevance();
    assert!(!footer_text(&mut app).contains("Copilot"));

    // A late-arriving result may update the cache, but relevance gates the
    // footer, so it cannot make the provider reappear.
    app.copilot_limits.set_state_for_test(
        Some("Premium requests remaining 2 / 10".into()),
        false,
        false,
        false,
    );
    app.sync_limit_relevance();
    assert!(!footer_text(&mut app).contains("Copilot"));
    assert!(!footer_text(&mut app).contains("Premium requests"));
}

#[test]
fn muse_relevance_switches_preserve_cached_snapshot_and_request_refresh() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_interactive(&mut app, InteractiveHarness::Muse);
    let now_ms = crate::muse::usage::now();
    let cached = crate::muse::usage::Allowance::fixture(
        Some("Pro"),
        now_ms,
        Some((25.0, now_ms + 3_600_000)),
        None,
    );
    app.muse_limits = crate::tui::harness_limits::MuseLimits::from_cached(Some(cached.clone()));
    app.sync_limit_relevance();
    assert!(app.limit_relevance.muse);
    assert!(footer_text(&mut app).contains("Muse 5h 75%"));

    app.muse_limits.next = Some(Instant::now() + Duration::from_secs(300));
    select_interactive(&mut app, InteractiveHarness::Codex);
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.muse);
    assert!(!footer_text(&mut app).contains("Muse"));
    assert_eq!(app.muse_limits.snapshot_for_test(), Some(&cached));
    assert!(app.muse_limits.next.is_none());
    assert!(!app.muse_limits.pending_for_test());

    select_interactive(&mut app, InteractiveHarness::Muse);
    app.sync_limit_relevance();
    assert!(app.limit_relevance.muse);
    assert_eq!(app.muse_limits.snapshot_for_test(), Some(&cached));
    assert!(app.muse_limits.next.is_none());
    assert!(footer_text(&mut app).contains("Muse 5h 75%"));
}

#[test]
fn no_relevant_provider_removes_whole_footer_field_despite_codex_data() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.workflow_id = "missing_workflow".to_owned();
    app.harness_limits = vec![codex_available_limit_entry(70.0, 90.0, None, None)];
    app.sync_limit_relevance();
    assert!(app.limit_relevance.providers.is_empty());
    assert_eq!(app.footer_field(FooterField::HarnessLimits), None);
    assert!(!footer_text(&mut app).contains("Codex"));
}

#[test]
fn explicit_overview_lists_all_providers_and_close_removes_its_requests() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.workflow_id = "missing_workflow".to_owned();
    app.sync_limit_relevance();
    assert!(
        app.limit_relevance.providers.is_empty(),
        "footer stays empty"
    );

    // Seed future deadlines so opening the overview must clear them.
    app.claude_limits.next = Some(Instant::now() + Duration::from_secs(300));
    app.muse_limits.next = Some(Instant::now() + Duration::from_secs(300));
    app.open_limits_view(Rect::new(2, 14, 18, 1), LimitsView::Overview);
    assert!(app.claude_limits.next.is_none(), "claude read requested");
    assert!(app.muse_limits.next.is_none(), "muse read requested");
    assert!(
        app.next_opencode_limits_deadline(Instant::now()).is_some(),
        "opencode read requested"
    );

    let buffer = render_to_buffer(&mut app, 180, 60);
    let text = buffer_to_text(&buffer);
    let headers = [
        "Codex Usage",
        "Antigravity",
        "OpenCode",
        "Muse",
        "Claude Code",
        "Copilot",
    ];
    let mut previous = 0;
    for header in headers {
        let position = text
            .find(header)
            .unwrap_or_else(|| panic!("missing {header} in overview:\n{text}"));
        assert!(
            position >= previous,
            "{header} out of canonical order:\n{text}"
        );
        previous = position;
    }
    let copilot_row = app
        .copilot_limits
        .detail_row()
        .into_line(app.palette, Default::default())
        .to_string();
    assert!(copilot_row.contains("Refreshing"), "{copilot_row}");

    // Closing removes only the inspection request.
    app.harness_limits_overlay = None;
    app.sync_limit_relevance();
    let copilot_row = app
        .copilot_limits
        .detail_row()
        .into_line(app.palette, Default::default())
        .to_string();
    assert!(
        copilot_row.contains("unavailable"),
        "closed overview must not keep requesting: {copilot_row}"
    );
    assert!(
        !app.copilot_overlay_direct(),
        "no explicit copilot demand after close"
    );
    assert!(!app.muse_overlay_direct() && !app.claude_overlay_direct());
    assert!(
        app.next_opencode_limits_deadline(Instant::now()).is_none(),
        "closed overview removes its opencode inspection request"
    );
}
