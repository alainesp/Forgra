use super::*;
use crate::antigravity_limits::Snapshot;

fn snapshot() -> Snapshot {
    serde_json::from_value(json!({
        "model": {"id": "Gemini 4 Neon (XHigh)"},
        "quota": {
            "gemini-5h": {"remaining_fraction": 0.82, "reset_in_seconds": 180},
            "gemini-weekly": {"remaining_fraction": 0.64, "reset_time": "2099-12-31T16:00:00Z"},
            "gemini-argon-wtu-weekly": {"remaining_fraction": 0.93},
            "3p-5h": {"remaining_fraction": 0.15},
            "3p-weekly": {"remaining_fraction": 0.39}
        }
    }))
    .unwrap()
}

fn select_chat(app: &mut TuiApp, model: Option<&str>) {
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer
        .targets
        .entry(InteractiveHarness::Antigravity)
        .or_default()
        .model = model.map(str::to_owned);
}

fn models_footer(app: &mut TuiApp, now: i64) -> Vec<String> {
    app.sync_limit_relevance();
    app.agy_limits.footer_entries(now)
}

#[test]
fn opencode_tracks_only_opencode_quota_models() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.agy_limits.finish(Ok(snapshot()), 100);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::OpenCode;
    assert!(models_footer(&mut app, 100).is_empty());
    assert!(!app.limit_relevance.codex);

    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::OpenCode,
        "Chat".into(),
        root,
        None,
        vec![],
        vec![],
        1,
    );
    record.push_running_turn(Some("anthropic/claude-sonnet-5-5".into()), None);
    app.interactive_sessions.push(record);
    assert!(models_footer(&mut app, 100).is_empty());
    assert!(!app.limit_relevance.codex);
    assert_eq!(
        crate::tui::harness_limits::QuotaModel::new(
            HarnessKind::OpenCode,
            Some("anthropic/claude-sonnet-5-5".into())
        ),
        Some(crate::tui::harness_limits::QuotaModel::OpenCode(Some(
            "anthropic/claude-sonnet-5-5".into()
        )))
    );
}

#[test]
fn difficulty_quota_and_preview_follow_possible_providers_without_io() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
        "roles":{"review_low":"low","implement_low":"small"},
        "harness_profiles":{
            "low":{"harness":"antigravity","model":"Claude Opus","effort":"High"},
            "small":{"harness":"codex","effort":"medium"}
        }
    }"#,
    );
    let mut app = test_app(root);
    let id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&id).unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let preview = app.composer_workflow_graph_layout(&id, &graph);
        assert_eq!(preview.nodes[5].detail, "Multiple / Multiple / Multiple");
        assert_eq!(preview.nodes[2].detail, "Codex / Astra 6.3 / Multiple");
        assert_eq!(models_footer(&mut app, 100), ["Agy 3P loading"]);
    }
    app.workflow_overrides
        .entry(id.clone())
        .or_default()
        .insert(
            "review".into(),
            WorkflowNodeOverride {
                harness: Some(HarnessKind::Codex),
                ..Default::default()
            },
        );
    assert!(models_footer(&mut app, 100).is_empty());
    assert_eq!(
        app.composer_workflow_graph_layout(&id, &graph).nodes[5].detail,
        "Codex / Astra 6.3 / medium"
    );
}

#[test]
fn harness_limits_preview_and_cancel_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.focus_pane = FocusPane::Composer;
    app.footer_config.fields = vec![FooterField::HarnessLimits];
    let sample = crate::antigravity_limits::parse_usage(include_bytes!(
        "../../../tests/fixtures/agy_usage.json"
    ))
    .unwrap();
    assert!(sample.model.is_none());
    for key in [KeyCode::Esc, KeyCode::Enter] {
        app.composer.popover = Some(ComposerPopover::WorkflowHarness {
            step_id: "plan".into(),
            selected: 1,
        });
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            assert!(!render_to_text(&mut app, 240, 30).contains("Agy loading"));
        }
        app.handle_composer_popover_key(KeyEvent::new(key, KeyModifiers::NONE));
        if key == KeyCode::Esc {
            assert!(models_footer(&mut app, 100).is_empty());
        }
    }
    let _guard = crate::tui::guarded_fs::forbid_io();
    assert!(render_to_text(&mut app, 240, 30).contains("Agy loading"));
    app.agy_limits
        .finish(Ok(sample), OffsetDateTime::now_utc().unix_timestamp());
    for _ in 0..2 {
        app.handle_key(
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(render_to_text(&mut app, 240, 30).contains("Agy 5h 82% wk 64%"));
    }
    select_chat(&mut app, None);
    assert_eq!(models_footer(&mut app, 100), ["Agy 5h 82% wk 64%"]);
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        crate::harness_catalog::parse_antigravity_models("Other model (High)").unwrap(),
    );
    assert_eq!(models_footer(&mut app, 100), ["Agy 5h 82% wk 64%"]);
    select_chat(&mut app, Some("Other model"));
    assert!(models_footer(&mut app, 100).is_empty());
}

#[test]
fn harness_limits_draft_survives_tab_switch_until_acp_reports_model() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(
        InteractiveHarness::Antigravity,
        InteractivePreset::Default,
        0,
    );
    let id = app.active_pane_tab_id().unwrap();
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
    app.composer.set_prompt("hello".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    app.open_core_tab(MainView::Dashboard);
    app.composer.mode = ComposerMode::Workflow;
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::AcpLaunchStarted(tokio::sync::oneshot::channel().0),
    );
    app.handle_codex_session_event(id, CodexSessionEvent::AcpOpened {
        session: crate::acp::Session {
            provider: Some(HarnessKind::Antigravity),
            completed_compaction_ids: Default::default(), last_session_usd: None, opencode_context: None,
            session_id: "s".into(), cwd: root,
            config: json!([{"category":"model","currentValue":"other","options":[{"value":"other","name":"Claude Opus 5.5"}]}]),
            commands: json!([]), images: None, copilot: None, writable_agent: None,
        }
    });
    assert_eq!(models_footer(&mut app, 100), ["Agy 3P loading"]);
    let turn = app
        .interactive_sessions
        .last_mut()
        .unwrap()
        .turns
        .last_mut()
        .unwrap();
    turn.request_usage
        .push(crate::artifacts::RequestUsageRecord {
            model: Some("Gemini 4 Carbon".into()),
            incomplete_reasons: vec!["requested_model_assumed".into()],
            ..Default::default()
        });
    assert_eq!(models_footer(&mut app, 100), ["Agy 3P loading"]);
    app.interactive_sessions
        .last_mut()
        .unwrap()
        .turns
        .last_mut()
        .unwrap()
        .request_usage[0]
        .incomplete_reasons
        .clear();
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
    app.activate_tab_by_id(id);
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
}

#[test]
fn harness_limits_saved_argon_remains_selectable_without_discovery() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
        "harness_profiles":{"shared":{"harness":"agy","model":"Orchestrator (Argon)"}},
        "roles":{"plan":"shared"}
    }"#,
    );
    let mut app = test_app(root);
    let model = "Orchestrator (Argon)";
    select_chat(&mut app, Some(model));
    for entries in [
        app.composer_model_entries(),
        app.settings_model_entries(HarnessRole::WorkflowPlan),
    ] {
        assert_eq!(
            entries.iter().filter(|entry| entry.value == model).count(),
            1
        );
    }
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
}

#[test]
fn antigravity_limits_use_reported_default_and_recognize_orchestrator_ids_and_labels() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.model_catalog = HarnessCatalog::with_static_fallbacks();
    let mut sample = snapshot();
    sample.model = serde_json::from_value(json!({
        "id": "gemini-pro-orchestrator-g1-pro", "display_name": "Orchestrator (Argon)"
    }))
    .unwrap();
    app.agy_limits.finish(Ok(sample), 100);
    for (model, expected) in [
        (None, "Agy 5h 82% wk 64%"),
        (Some("gemini-pro-orchestrator-g1-pro"), "Agy 5h 82% wk 64%"),
        (Some("Orchestrator (Argon)"), "Agy 5h 82% wk 64%"),
        (Some("Orchestrator (Carbon)"), "Agy 5h 82% wk 64%"),
        (Some("Hydrogen"), "Agy 5h 82% wk 64%"),
        (Some("Orchestrator (Neon)"), "Agy 5h 82% wk 64%"),
        (Some("gemini-pro-orchestrator-neon"), "Agy 5h 82% wk 64%"),
    ] {
        select_chat(&mut app, model);
        assert_eq!(models_footer(&mut app, 100), [expected], "{model:?}");
    }
}

#[test]
fn antigravity_limits_follow_acp_session_model_while_followup_runs() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.agy_limits.finish(Ok(snapshot()), 100);
    let mut tab = codex_session_stub("Antigravity chat");
    tab.harness = InteractiveHarness::Antigravity;
    tab.acp_settings = Some(crate::acp::Session {
        provider: Some(HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s-1".into(),
        cwd: root.clone(),
        config: json!([{"category": "model", "currentValue": "provider-id",
            "options": [{"value":"provider-id", "name":"Orchestrator (Argon)"}]}]),
        commands: json!([]),
        images: None,
        copilot: None,
        writable_agent: None,
    });
    let session_id = tab.session_id;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Chat".into(),
        root,
        None,
        vec![],
        vec![],
        tab_id,
    );
    record.id = session_id;
    record.push_running_turn(Some("Gemini 4 Neon".into()), None);
    record.turns[0].status = InteractiveSessionTurnStatus::Completed;
    record.push_running_turn(None, None);
    app.interactive_sessions.push(record);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    assert_eq!(models_footer(&mut app, 100), ["Agy 5h 82% wk 64%"]);
    app.interactive_sessions[0].turns[1].status = InteractiveSessionTurnStatus::Completed;
    assert!(models_footer(&mut app, 100).is_empty());
}

#[tokio::test]
async fn workflow_targets_keep_the_probe_launch_directory() {
    let Some(record) = crate::antigravity_limits::tests::fake_quota_record(
        "tui::tests::antigravity_limits::workflow_targets_keep_the_probe_launch_directory",
    ) else {
        return;
    };
    let (_temp, root) = crate::test_support::temp_git_repo();
    let launch = root.join("launch");
    fs::create_dir_all(&launch).unwrap();
    crate::harness_config::update_role_profile(&root, HarnessRole::WorkflowAsk, |profile| {
        profile.harness = HarnessKind::Antigravity;
        profile.model = Some("Gemini 4 Neon".into());
    })
    .unwrap();
    let mut app = test_app(launch.clone());
    assert_ne!(app.base_dir, app.state_dir);
    let nested = root.join("nested");
    let subdir = nested.join("src");
    fs::create_dir_all(&subdir).unwrap();
    init_git_repo(&nested);
    crate::harness_config::update_role_profile(&nested, HarnessRole::WorkflowAsk, |profile| {
        profile.harness = HarnessKind::Antigravity;
        profile.model = Some("Orchestrator (Argon)".into());
    })
    .unwrap();
    app.composer.workflow_id = "ask".into();
    app.composer.mode = ComposerMode::Workflow;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let shutdown = CancellationToken::new();
    for (path, scenario, expected) in [
        (&root, "success", "Agy 5h 82% wk 64%"),
        (&subdir, "success", "Agy 5h 82% wk 64%"),
        (&subdir, "unsupported", "Agy 5h 82% wk 64% stale"),
        (&subdir, "empty", "Agy 5h 82% wk 64% stale"),
        (&subdir, "no-buckets", "Agy 5h 82% wk 64% stale"),
        (&subdir, "malformed", "Agy 5h 82% wk 64% stale"),
        (&subdir, "positional-group", "Agy 5h 82% wk 64% stale"),
        (&subdir, "success", "Agy 5h 82% wk 64%"),
        (&root, "success", "Agy 5h 82% wk 64%"),
    ] {
        app.explorer.replace_rows(vec![ExplorerRow {
            name: path.to_string(),
            path: path.clone(),
            depth: 0,
            is_dir: true,
            expanded: false,
        }]);
        app.set_target_from_selected_explorer();
        app.sync_limit_relevance();
        fs::write(record.with_extension("scenario"), scenario).unwrap();
        let due = Instant::now() + HARNESS_LIMITS_REFRESH_INTERVAL;
        assert!(app.service_antigravity_limits(&tx, due, &shutdown));
        assert!(!app.service_antigravity_limits(&tx, due, &shutdown));
        let Some(TuiMessage::Refresh(TuiRefreshMessage::AntigravityLimits(result))) =
            rx.recv().await
        else {
            panic!("expected Antigravity quota refresh");
        };
        app.agy_limits.finish(result, 100);
        assert_eq!(models_footer(&mut app, 100), [expected], "{scenario}");
    }
    let records = fs::read_to_string(record).unwrap();
    assert_eq!(records.lines().count(), 9);
    for line in records.lines() {
        let call: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(call["args"], json!(["usage", "--json"]));
        let cwd = call["cwd"].as_str().unwrap();
        assert_eq!(
            fs::canonicalize(cwd).unwrap(),
            fs::canonicalize(&launch).unwrap()
        );
    }
}

#[test]
fn pending_quota_follows_diagram_and_keeps_last_good_projection() {
    let (_temp, root) = crate::test_support::temp_git_repo();
    let mut app = test_app(root.clone());
    select_chat(&mut app, Some("unknown"));
    let (_, id) = seed_detached_active_task(&mut app, &root, "ask");
    let path = task_metadata_path(&task_root(&root, id));
    let mut metadata: TaskMetadata = read_json(&path).unwrap();
    metadata.set_test_graph(app.workflow_graph_for_id("ask").unwrap());
    metadata.runtime_options = Some(app.workflow_options("ask"));
    metadata.steps[0].id = "ask".into();
    metadata.steps[0].status = StepStatus::Pending;
    write_json(path, &metadata).unwrap();
    for (document, expected) in [
        ("{}", vec![]),
        (
            r#"{"workflow_overrides":{"ask":{"ask":{"harness":"agy","model":"Gemini"}}}}"#,
            vec!["Agy loading"],
        ),
        ("{", vec!["Agy loading"]),
        ("{}", vec![]),
    ] {
        write_tui_config(&root, document);
        app.refresh_tasks();
        let _guard = crate::tui::guarded_fs::forbid_io();
        assert_eq!(models_footer(&mut app, 100), expected);
    }
}

#[test]
fn harness_limits_workflow_actual_replaces_only_its_preview() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_chat(&mut app, Some("unknown"));
    app.workflow_overrides
        .entry("ask".into())
        .or_default()
        .insert(
            "ask".into(),
            WorkflowNodeOverride {
                harness: Some(HarnessKind::Antigravity),
                ..Default::default()
            },
        );
    let (_, id) = seed_detached_active_task(&mut app, &root, "ask");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.set_test_graph(app.workflow_graph_for_id("ask").unwrap());
    metadata.runtime_options = Some(app.workflow_options("ask"));
    metadata.steps[0].id = "ask".into();
    metadata.record_step_execution_start("ask", 1, OffsetDateTime::now_utc());
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    app.capture_run_quota_models(&metadata);
    app.workflow_overrides.clear();
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
    let mut audit = dashboard_harness_invocation_audit(
        "ask",
        1,
        HarnessInvocationStatus::Running,
        "Claude",
        StepUsageMetrics::default(),
    );
    audit.harness = HarnessKind::Antigravity;
    audit.requested_model = None;
    let actual = audit.actual.take();
    store
        .write_harness_invocations("ask", std::slice::from_ref(&audit))
        .unwrap();
    app.refresh_tasks();
    let key = crate::acp::live_usage::InvocationKey {
        task: id,
        step: "ask".into(),
        execution: metadata.latest_step_execution("ask").unwrap().sequence,
        invocation: 1,
    };
    let registration = app.live_acp_usage.register(key, None);
    registration.handle.lock().prompts.insert(
        1,
        vec![crate::acp::live_usage::LiveSegment {
            model: Some("Claude".into()),
            assumed: true,
            ..Default::default()
        }],
    );
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
    registration.handle.lock().prompts.get_mut(&1).unwrap()[0].assumed = false;
    assert_eq!(models_footer(&mut app, 100), ["Agy 3P loading"]);
    drop(registration);
    audit.actual = actual;
    audit.status = HarnessInvocationStatus::Completed;
    store.write_harness_invocations("ask", &[audit]).unwrap();
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100), ["Agy 3P loading"]);
    select_chat(&mut app, Some("Carbon"));
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy loading", "Agy 3P loading"]
    );
    select_chat(&mut app, Some("unknown"));
    metadata.record_step_execution_start("ask", 2, OffsetDateTime::now_utc());
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
}

#[test]
fn antigravity_limits_include_resolver_audits_throughout_a_detached_run() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.agy_limits.finish(Ok(snapshot()), 100);
    select_chat(&mut app, Some("unknown"));
    for step in ["plan", "implement", "review", "git"] {
        app.workflow_overrides
            .entry("plan_implement_review".into())
            .or_default()
            .insert(
                step.into(),
                WorkflowNodeOverride {
                    harness: Some(HarnessKind::Antigravity),
                    model: Some("Gemini".into()),
                    ..Default::default()
                },
            );
    }
    let (key, id) = seed_detached_active_task(&mut app, &root, "plan_implement_review");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.set_test_graph(app.workflow_graph_for_id("plan_implement_review").unwrap());
    metadata.runtime_options = Some(app.workflow_options("plan_implement_review"));
    metadata.steps[0].id = "implement".into();
    metadata.record_step_execution_start("implement", 1, OffsetDateTime::now_utc());
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100), ["Agy 5h 82% wk 64%"]);
    assert!(!app.limit_relevance.codex);
    let mut resolver = dashboard_harness_invocation_audit(
        "implement_preflight_conflict_resolution",
        1,
        HarnessInvocationStatus::Running,
        "Claude Opus",
        StepUsageMetrics::default(),
    );
    resolver.harness = HarnessKind::Antigravity;
    resolver.role = Some(HarnessRole::ConflictResolution);
    resolver.actual = None;
    store
        .write_harness_invocations("implement", std::slice::from_ref(&resolver))
        .unwrap();
    app.refresh_tasks();
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy 5h 82% wk 64%", "Agy 3P 5h 15% wk 39%"]
    );
    resolver.status = HarnessInvocationStatus::Completed;
    let mut estimate = dashboard_harness_invocation_audit(
        "implement_eta",
        2,
        HarnessInvocationStatus::Running,
        "gpt-5",
        StepUsageMetrics::default(),
    );
    estimate.harness = HarnessKind::Codex;
    estimate.role = Some(HarnessRole::Fast);
    store
        .write_harness_invocations("implement", &[resolver, estimate])
        .unwrap();
    app.refresh_tasks();
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy 5h 82% wk 64%", "Agy 3P 5h 15% wk 39%"]
    );
    assert!(app.limit_relevance.codex);
    metadata.status = TaskStatus::WaitingForUser;
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    app.refresh_tasks();
    assert!(app.active_tasks.contains_key(&key));
    assert!(models_footer(&mut app, 100).is_empty());
    assert!(!app.limit_relevance.codex);
    metadata.status = TaskStatus::Running;
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100).len(), 2);
    assert!(app.limit_relevance.codex);
    app.active_tasks.remove(&key);
    metadata.status = TaskStatus::Completed;
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    app.refresh_tasks();
    assert!(models_footer(&mut app, 100).is_empty());
    assert!(!app.limit_relevance.codex);
}

#[test]
fn antigravity_limits_passive_window_never_starts_a_quota_probe() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    let mut passive = test_app(root);
    assert!(owner.owns_workspace() && !passive.owns_workspace());
    select_chat(&mut passive, Some("Gemini"));
    passive.sync_limit_relevance();
    let (tx, _rx) = mpsc::unbounded_channel();
    let shutdown = CancellationToken::new();
    // No async runtime is present. A spawned probe would panic here.
    assert!(passive.service_antigravity_limits(&tx, Instant::now(), &shutdown));
    assert_eq!(models_footer(&mut passive, 100), ["Agy unavailable"]);
    assert!(!passive.service_antigravity_limits(&tx, Instant::now(), &shutdown));
}

#[test]
fn antigravity_limits_track_composer_detached_mixed_run_and_active_chat() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.agy_limits.finish(Ok(snapshot()), 100);
    app.composer.workflow_id = "plan_implement_review".into();
    app.composer.mode = ComposerMode::Workflow;
    let id = app.composer.workflow_id.clone();
    let overrides = app.workflow_overrides.entry(id.clone()).or_default();
    for (step, model) in [("implement", "Gemini 4 Argon"), ("review", "Claude Opus")] {
        overrides.insert(
            step.into(),
            WorkflowNodeOverride {
                harness: Some(HarnessKind::Antigravity),
                model: Some(model.into()),
                ..Default::default()
            },
        );
    }
    overrides.insert(
        "plan".into(),
        WorkflowNodeOverride {
            harness: Some(HarnessKind::Antigravity),
            model: Some("Gemini 4 Neon".into()),
            ..Default::default()
        },
    );
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy 5h 82% wk 64%", "Agy 3P 5h 15% wk 39%"]
    );
    // Git and the independent Classification request still use Codex.
    assert!(app.limit_relevance.codex);
    app.workflow_overrides.get_mut(&id).unwrap().insert(
        "git".into(),
        WorkflowNodeOverride {
            harness: Some(HarnessKind::Antigravity),
            model: Some("Claude".into()),
            ..Default::default()
        },
    );
    assert_eq!(models_footer(&mut app, 100).len(), 2);
    assert!(app.limit_relevance.codex);
    app.set_role_profile(
        HarnessRole::Classification,
        HarnessProfile {
            harness: HarnessKind::Antigravity,
            model: Some("Gemini 4 Neon".into()),
            ..crate::harness_config::default_profile_for_role(HarnessRole::Classification)
        },
    );
    assert_eq!(models_footer(&mut app, 100).len(), 2);
    assert!(!app.limit_relevance.codex);
    app.workflow_overrides.get_mut(&id).unwrap().remove("git");
    let saved_options = app.workflow_options(&id);
    let graph = app.workflow_graph_for_id(&id).unwrap();
    app.workflow_overrides
        .get_mut(&id)
        .unwrap()
        .remove("review");
    assert_eq!(models_footer(&mut app, 100), ["Agy 5h 82% wk 64%"]);
    let (key, task_id) = seed_detached_active_task(&mut app, &root, &id);
    let metadata_path = task_metadata_path(&task_root(&root, task_id));
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    metadata.set_test_graph(graph);
    metadata.runtime_options = Some(saved_options);
    write_json(metadata_path, &metadata).unwrap();
    app.refresh_tasks();
    select_chat(&mut app, None);
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy 5h 82% wk 64%", "Agy 3P 5h 15% wk 39%"]
    );

    let mut chat = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Chat".into(),
        root,
        None,
        vec![],
        vec![],
        1,
    );
    chat.push_running_turn(Some("GPT-OSS 120B".into()), None);
    app.interactive_sessions.push(chat);
    assert_eq!(models_footer(&mut app, 100).len(), 2);
    app.active_tasks.remove(&key);
    app.recent_tasks
        .iter_mut()
        .find(|t| t.metadata.id == task_id)
        .unwrap()
        .metadata
        .status = TaskStatus::Completed;
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy 5h 82% wk 64%", "Agy 3P 5h 15% wk 39%"]
    );
    app.composer.interactive_harness = InteractiveHarness::Codex;
    assert_eq!(models_footer(&mut app, 100), ["Agy 3P 5h 15% wk 39%"]);
    app.interactive_sessions[0].turns[0].status = InteractiveSessionTurnStatus::Completed;
    app.set_role_profile(
        HarnessRole::WorkflowReview,
        HarnessProfile {
            harness: HarnessKind::Antigravity,
            ..crate::harness_config::default_profile_for_role(HarnessRole::WorkflowReview)
        },
    );
    assert!(models_footer(&mut app, 100).is_empty());
    select_chat(&mut app, None);
    assert_eq!(models_footer(&mut app, 100), ["Agy 5h 82% wk 64%"]);
    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(!app.service_antigravity_limits(&tx, Instant::now(), &CancellationToken::new()));
}

#[test]
fn antigravity_limits_use_projected_settings_for_a_running_task_in_another_checkout() {
    let (_temp, root) = temp_root();
    let (_target_temp, target) = crate::test_support::temp_git_repo();
    let mut app = test_app(root.clone());
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.agy_limits.finish(Ok(snapshot()), 100);
    let (key, task_id) = seed_detached_active_task(&mut app, &root, "ask");
    app.active_tasks.remove(&key);
    let path = task_metadata_path(&task_root(&root, task_id));
    let mut metadata: TaskMetadata = read_json(&path).unwrap();
    metadata.set_test_graph(app.workflow_graph_for_id("ask").unwrap());
    metadata.target = target.clone();
    write_json(path, &metadata).unwrap();
    let role = HarnessRole::WorkflowAsk;
    crate::harness_config::update_role_profile(&target, role, |profile| {
        profile.harness = HarnessKind::Antigravity;
        profile.model = Some("Gemini 4 Argon".into());
    })
    .unwrap();
    app.refresh_tasks();
    // A later role change must not replace the model captured for this run.
    crate::harness_config::update_role_profile(&target, role, |profile| {
        profile.model = Some("Claude Opus".into());
    })
    .unwrap();
    assert_eq!(models_footer(&mut app, 100), ["Agy 5h 82% wk 64%"]);
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100), ["Agy 5h 82% wk 64%"]);
}

#[test]
fn antigravity_limits_unknown_model_stale_failure_and_reset() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_chat(&mut app, Some("Mystery Model"));
    assert!(models_footer(&mut app, 100).is_empty());
    app.agy_limits
        .finish(Err("workspace trust required".into()), 100);
    assert!(models_footer(&mut app, 100).is_empty());
    app.agy_limits.finish(Ok(snapshot()), 100);
    assert!(models_footer(&mut app, 100).is_empty());
    select_chat(&mut app, Some("Gemini"));
    app.agy_limits.finish(Err("please sign in".into()), 210);
    assert!(models_footer(&mut app, 279).contains(&"Agy 5h 82% wk 64% stale".into()));
    assert!(models_footer(&mut app, 280).contains(&"Agy 5h reset wk 64% stale".into()));
    select_chat(&mut app, Some("Mystery Model"));
    app.sync_limit_relevance();
    let lines = app
        .agy_limits
        .detail_rows(280)
        .into_iter()
        .map(|row| {
            row.into_line(ThemePalette::default(), Default::default())
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    for expected in [
        "Mystery Model",
        "Stale balances: 3m ago",
        "please sign in",
        "\n3rdParty\n",
        "\nGemini\n",
        "\nArgon\n",
        "  5h      reset  (resets now)",
        "  weekly    64%  (resets in ",
        "  weekly    93%  reset unavailable",
    ] {
        assert!(lines.contains(expected), "missing {expected} in {lines}");
    }
    assert!(!lines.contains("82%"));
    assert!(!lines.contains("2099-12-31T16:00:00Z"));
    assert!(!lines.contains("1970-01-01T"));

    let four_days_before_reset = time::macros::datetime!(2099-12-27 16:00 UTC).unix_timestamp();
    assert!(
        app.agy_limits
            .detail_rows(four_days_before_reset)
            .into_iter()
            .any(|row| row
                .into_line(ThemePalette::default(), Default::default())
                .to_string()
                == "  weekly    64%  (resets in 4d)")
    );
}

#[test]
fn antigravity_limits_align_detail_columns_across_groups_in_terminal_cells() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_chat(&mut app, Some("Claude Opus"));
    let sample = serde_json::from_value(json!({"quota": {
        "3p-5h": {"remaining_fraction": 0.30, "reset_in_seconds": 14400},
        "3p-weekly": {"remaining_fraction": 0.68, "reset_in_seconds": 518400},
        "gemini-5h": {"remaining_fraction": 0.05},
        "gemini-weekly": {"remaining_fraction": 1.0},
        "gemini-argon-wtu-5h": {"disabled": true, "reset_in_seconds": 14400},
        "gemini-argon-wtu-weekly": {"remaining_amount": 12.5},
        "gemini-argon-wtu-長時間枠": {}
    }}))
    .unwrap();
    app.agy_limits.finish(Ok(sample), 100);
    assert_eq!(models_footer(&mut app, 100), ["Agy 3P 5h 30% wk 68%"]);

    let rows: Vec<_> = app
        .agy_limits
        .detail_rows(100)
        .into_iter()
        .map(|row| {
            row.into_line(ThemePalette::default(), Default::default())
                .to_string()
        })
        .collect();
    assert_eq!(
        &rows[1..],
        [
            "3rdParty",
            "  5h                30%  (resets in 4h)",
            "  weekly            68%  (resets in 6d)",
            "Gemini",
            "  5h                 5%  reset unavailable",
            "  weekly           100%  reset unavailable",
            "Argon",
            "  5h        disabled     (resets in 4h)",
            "  weekly           12.5  reset unavailable",
            "  長時間枠  unavailable  reset unavailable",
        ]
    );
}

#[test]
fn antigravity_limits_click_targets_overflow_and_keyboard_palette() {
    let (_temp, root) = temp_root();
    let (mut app, tx, log_tx) = test_app_with_channels(root);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits = vec![harness_limit_entry_with_reset_credit_expiries(1)];
    select_chat(&mut app, Some("Gemini"));
    for (harness, model) in [
        (InteractiveHarness::Codex, "gpt"),
        (InteractiveHarness::Antigravity, "Claude"),
    ] {
        let mut chat = InteractiveSessionRecord::new(
            harness,
            "Chat".into(),
            app.base_dir.clone(),
            None,
            vec![],
            vec![],
            1,
        );
        chat.push_running_turn(Some(model.into()), None);
        app.interactive_sessions.push(chat);
    }
    app.agy_limits.finish(
        Ok(snapshot()),
        time::macros::datetime!(2099-12-25 16:00 UTC).unix_timestamp(),
    );
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log_tx)
            .unwrap()
    };
    for width in [33, 75, 150] {
        let buffer = render_to_buffer(&mut app, width, 14);
        let text = buffer_to_text(&buffer);
        let footer = text.lines().last().unwrap();
        let check_group = |group: &str, colored: &[(&str, FooterTone)]| {
            let (x, y) = buffer_fragment_position(&buffer, group, group);
            assert_eq!(y, 13);
            let hit = app
                .layout
                .footer_field_hits
                .iter()
                .find(|hit| hit.view == LimitsView::Antigravity && hit.area.x == x)
                .unwrap();
            assert_eq!(hit.area.width as usize, group.len());
            for i in 0..group.len() {
                let tone = colored
                    .iter()
                    .find_map(|&(part, tone)| {
                        let start = group.find(part).unwrap();
                        (start..start + part.len()).contains(&i).then_some(tone)
                    })
                    .unwrap_or(FooterTone::Muted);
                assert_eq!(
                    Some(buffer[(x + i as u16, y)].fg),
                    app.palette.footer_style(tone).fg,
                    "{group} column {i}"
                );
            }
        };
        if width == 33 {
            assert!(footer.contains("Agy +2"), "{footer}");
            check_group("Agy +2", &[]);
        }
        if width == 150 {
            check_group("Agy 5h 82% wk 64%", &[("64%", FooterTone::Error)]);
            check_group("Agy 3P 5h 15% wk 39%", &[("15%", FooterTone::Warning)]);
        }
        let hits = app.layout.footer_field_hits.clone();
        for hit in hits {
            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y,
            ));
            let text = render_to_text(&mut app, width, 14);
            assert_eq!(app.harness_limits_overlay.as_ref().unwrap().view, hit.view);
            if hit.view == LimitsView::Antigravity {
                assert!(text.contains("Antigravity Harness Limits"));
                assert!(app.layout.banked_reset_hits.is_empty());
                key(&mut app, KeyCode::Enter);
                assert!(!app.confirming_banked_reset());
                key(&mut app, KeyCode::End);
                let overlay = app.harness_limits_overlay.as_ref().unwrap();
                assert_eq!(overlay.scroll, overlay.max_scroll);
            } else {
                assert!(text.contains("Codex Usage"));
            }
            key(&mut app, KeyCode::Esc);
        }
    }
    // An unavailable selection still counts in the narrow footer and opens the dialog.
    let mut sample = snapshot();
    sample
        .quota
        .retain(|key, _| !matches!(key.as_str(), "gemini-5h" | "gemini-weekly"));
    app.agy_limits
        .finish(Ok(sample), OffsetDateTime::now_utc().unix_timestamp());
    let mut chat = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Chat".into(),
        app.base_dir.clone(),
        None,
        vec![],
        vec![],
        1,
    );
    chat.push_running_turn(Some("Orchestrator (Argon)".into()), None);
    app.interactive_sessions.push(chat);
    assert!(render_to_text(&mut app, 150, 14).contains("Agy unavailable"));
    app.footer_config.fields = vec![FooterField::HarnessLimits];
    app.footer_config.right_fields = vec![FooterField::WorkspacePath];
    let text = render_to_text(&mut app, 24, 14);
    assert!(text.lines().last().unwrap().starts_with("Agy +2"));
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|h| h.view == LimitsView::Antigravity)
        .unwrap();
    assert_eq!(hit.area.width, 6);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().view,
        LimitsView::Antigravity
    );
    assert!(render_to_text(&mut app, 120, 42).contains("did not report the Gemini quota group"));
    key(&mut app, KeyCode::Esc);
    app.footer_config.fields.clear();
    app.footer_config.right_fields.clear();
    app.composer.interactive_harness = InteractiveHarness::Codex;
    render_to_text(&mut app, 120, 30);
    assert!(app.layout.footer_field_hits.is_empty());
    app.command_palette = Some(CommandPalette {
        query: "antigravity harness limits".into(),
        selected: 0,
    });
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().view,
        LimitsView::Overview
    );
    assert!(render_to_text(&mut app, 120, 42).contains("3rdParty"));
    key(&mut app, KeyCode::Esc);
    select_chat(&mut app, None);
    app.command_palette = Some(CommandPalette {
        query: "harness limits".into(),
        selected: 0,
    });
    key(&mut app, KeyCode::Enter);
    let text = render_to_text(&mut app, 120, 42);
    assert!(text.contains("Codex Usage") && text.contains("Argon") && text.contains("3rdParty"));
}

#[test]
fn harness_limits_empty_selection_hides_both_zones_and_only_provider_warnings() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.footer_config.fields = vec![FooterField::HarnessLimits];
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.status_message = None;
    select_chat(&mut app, None);
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
        app.harness_limits_generation,
        HarnessLimitsRefresh {
            entries: Some(vec![HarnessLimitEntry {
                harness: HarnessKind::Codex,
                status: HarnessLimitStatus::Error {
                    message: "provider failed".into(),
                },
            }]),
            warning: Some("configuration warning".into()),
        },
    )));
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        crate::harness_catalog::parse_antigravity_models("Other model (High)").unwrap(),
    );
    for model in [None, Some("Auto"), Some("unknown")] {
        select_chat(&mut app, model);
        let text = render_to_text(&mut app, 120, 14);
        if model.is_none() {
            assert_eq!(
                text.lines().last().unwrap().matches("Agy loading").count(),
                2,
                "{text}"
            );
            assert_eq!(app.layout.footer_field_hits.len(), 2);
        } else {
            assert!(text.lines().last().unwrap().trim().is_empty());
            assert!(app.layout.footer_field_hits.is_empty());
        }
        assert_eq!(app.footer_message().unwrap().0, "configuration warning");
    }
    assert!(
        app.codex_limits_warning
            .as_ref()
            .unwrap()
            .contains("provider failed")
    );
    app.composer.interactive_harness = InteractiveHarness::Codex;
    let text = render_to_text(&mut app, 120, 14);
    let footer = text.lines().last().unwrap();
    assert_eq!(footer.matches("Codex unavailable").count(), 2);
    assert_eq!(app.layout.footer_field_hits.len(), 2);
    // The Codex usage failure never succeeded in this session, so the footer
    // stays quiet about it and shows the local configuration warning. The
    // detailed error remains in `codex_limits_warning` above.
    assert_eq!(app.footer_message().unwrap().0, "configuration warning");
}

#[test]
fn harness_limits_named_loading_failures_and_inherited_background_model() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_chat(&mut app, Some("Neon"));
    let mut chat = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Chat".into(),
        root,
        None,
        vec![],
        vec![],
        1,
    );
    chat.push_running_turn(Some("Claude".into()), None);
    chat.turns[0].status = InteractiveSessionTurnStatus::Completed;
    chat.push_running_turn(None, None);
    app.interactive_sessions.push(chat);
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy loading", "Agy 3P loading"]
    );
    select_chat(&mut app, Some("GPT"));
    assert_eq!(models_footer(&mut app, 100), ["Agy 3P loading"]);
    app.agy_limits.finish(Err("read failed".into()), 100);
    select_chat(&mut app, Some("Argon"));
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy unavailable", "Agy 3P unavailable"]
    );
    app.interactive_sessions[0].turns[1].status = InteractiveSessionTurnStatus::Completed;
    assert_eq!(models_footer(&mut app, 100), ["Agy unavailable"]);
}

#[test]
fn harness_limits_concurrent_codex_tasks_release_the_last_group_on_completion() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_chat(&mut app, Some("unknown"));
    let mut ids = Vec::new();
    for _ in 0..2 {
        let (key, id) = seed_detached_active_task(&mut app, &root, "ask");
        let path = task_metadata_path(&task_root(&root, id));
        let mut metadata: TaskMetadata = read_json(&path).unwrap();
        metadata.set_test_graph(app.workflow_graph_for_id("ask").unwrap());
        app.capture_run_quota_models(&metadata);
        app.sync_limit_relevance();
        assert!(app.limit_relevance.codex);
        write_json(path, &metadata).unwrap();
        app.active_tasks.remove(&key);
        ids.push(id);
    }
    app.refresh_tasks();
    for (index, id) in ids.into_iter().enumerate() {
        for status in [
            TaskStatus::Queued,
            TaskStatus::WaitingForUser,
            TaskStatus::WaitingForDependencies,
            TaskStatus::Blocked,
            TaskStatus::Stopped,
            TaskStatus::Failed,
            TaskStatus::CompletedPendingDelivery,
            TaskStatus::Completed,
        ] {
            app.recent_tasks
                .iter_mut()
                .find(|task| task.metadata.id == id)
                .unwrap()
                .metadata
                .status = status;
            app.sync_limit_relevance();
            assert_eq!(app.limit_relevance.codex, index == 0, "{status:?}");
        }
    }
}

#[tokio::test]
async fn harness_limits_codex_demand_coalesces_and_respects_ownership_and_cache() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut passive = test_app(root);
    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(!passive.start_harness_limits_refresh(&tx));
    select_chat(&mut app, Some("Gemini"));
    app.sync_limit_relevance();
    let generation = app.begin_harness_limits_refresh();
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.sync_limit_relevance();
    assert!(app.limit_relevance.codex_read_due);
    assert!(!app.start_harness_limits_refresh(&tx));
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
        generation,
        HarnessLimitsRefresh {
            entries: Some(vec![]),
            warning: None,
        },
    )));
    assert!(app.limit_relevance.codex_read_due);
    let generation = app.begin_harness_limits_refresh();
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
        generation,
        HarnessLimitsRefresh {
            entries: Some(vec![codex_available_limit_entry(20.0, 30.0, None, None)]),
            warning: None,
        },
    )));
    select_chat(&mut app, Some("Gemini"));
    app.sync_limit_relevance();
    assert!(!app.limit_relevance.codex);
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.sync_limit_relevance();
    assert!(app.limit_relevance.codex);
    assert!(!app.limit_relevance.codex_read_due);
}

#[test]
fn harness_limits_refresh_target_profiles_with_the_workflow_preview() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    init_git_repo(&nested);
    let mut app = test_app(root);
    app.explorer.replace_rows(vec![ExplorerRow {
        name: "nested".into(),
        path: nested.clone(),
        depth: 0,
        is_dir: true,
        expanded: false,
    }]);
    app.set_target_from_selected_explorer();
    assert!(models_footer(&mut app, 100).is_empty());
    write_forgra_config(
        &nested,
        r#"{
            "harness_profiles": {"git": {"harness": "antigravity", "model": "Gemini 3.5 Flash"}},
            "roles": {"git": "git"}
        }"#,
    );
    app.refresh_project_state();
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
    assert!(app.limit_relevance.codex);
}

#[test]
fn harness_limits_codex_demand_refreshes_if_either_window_has_reset() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    for (short, weekly, due) in [
        (i64::MAX, i64::MAX, false),
        (1, i64::MAX, true),
        (i64::MAX, 1, true),
    ] {
        select_chat(&mut app, Some("Gemini"));
        app.sync_limit_relevance();
        app.harness_limits = vec![codex_available_limit_entry(
            100.0,
            20.0,
            Some(short),
            Some(weekly),
        )];
        app.composer.interactive_harness = InteractiveHarness::Codex;
        app.sync_limit_relevance();
        assert_eq!(app.limit_relevance.codex_read_due, due);
    }
}
