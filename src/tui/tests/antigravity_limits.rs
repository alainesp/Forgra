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
    app.sync_antigravity_models();
    app.agy_limits.footer_entries(now)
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
        (None, "Agy Argon wk 93%"),
        (Some("gemini-pro-orchestrator-g1-pro"), "Agy Argon wk 93%"),
        (Some("Orchestrator (Argon)"), "Agy Argon wk 93%"),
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
        last_session_usd: None,
        session_id: "s-1".into(),
        cwd: root.clone(),
        config: json!([{"category": "model", "currentValue": "provider-id",
            "options": [{"value":"provider-id", "name":"Orchestrator (Argon)"}]}]),
        commands: json!([]),
        images: None,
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
    assert_eq!(models_footer(&mut app, 100), ["Agy Argon wk 93%"]);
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
        (&subdir, "argon", "Agy Argon wk 93%"),
        (&subdir, "unsupported", "Agy Argon wk 93% stale"),
        (&subdir, "empty", "Agy Argon wk 93% stale"),
        (&subdir, "no-buckets", "Agy Argon wk 93% stale"),
        (&subdir, "malformed", "Agy Argon wk 93% stale"),
        (&subdir, "positional-group", "Agy Argon wk 93% stale"),
        (&subdir, "success", "Agy Argon unavailable"),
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
        app.sync_antigravity_models();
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
fn antigravity_limits_include_resolver_audits_throughout_a_detached_run() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.agy_limits.finish(Ok(snapshot()), 100);
    let (key, id) = seed_detached_active_task(&mut app, &root, "plan_implement_review");
    app.active_tasks.remove(&key);
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.set_test_graph(app.workflow_graph_for_id("plan_implement_review").unwrap());
    metadata.steps[0].id = "implement".into();
    metadata.record_step_execution_start("implement", 1, OffsetDateTime::now_utc());
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    app.refresh_tasks();
    assert!(models_footer(&mut app, 100).is_empty());
    let mut resolver = dashboard_harness_invocation_audit(
        "implement_preflight_conflict_resolution",
        1,
        HarnessInvocationStatus::Running,
        "Orchestrator (Argon)",
        StepUsageMetrics::default(),
    );
    resolver.harness = HarnessKind::Antigravity;
    resolver.role = Some(HarnessRole::ConflictResolution);
    resolver.actual = None;
    store
        .write_harness_invocations("implement", std::slice::from_ref(&resolver))
        .unwrap();
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100), ["Agy Argon wk 93%"]);
    resolver.status = HarnessInvocationStatus::Completed;
    let implement = dashboard_harness_invocation_audit(
        "implement",
        2,
        HarnessInvocationStatus::Running,
        "gpt-5",
        StepUsageMetrics::default(),
    );
    store
        .write_harness_invocations("implement", &[resolver, implement])
        .unwrap();
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100), ["Agy Argon wk 93%"]);
    metadata.status = TaskStatus::Completed;
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    app.refresh_tasks();
    assert!(models_footer(&mut app, 100).is_empty());
}

#[test]
fn antigravity_limits_passive_window_never_starts_a_quota_probe() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    let mut passive = test_app(root);
    assert!(owner.owns_workspace() && !passive.owns_workspace());
    select_chat(&mut passive, None);
    passive.sync_antigravity_models();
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
        [
            "Agy 5h 82% wk 64%",
            "Agy Argon wk 93%",
            "Agy 3P 5h 15% wk 39%"
        ]
    );
    let saved_options = app.workflow_options(&id);
    let graph = app.workflow_graph_for_id(&id).unwrap();
    app.workflow_overrides
        .get_mut(&id)
        .unwrap()
        .remove("review");
    assert_eq!(
        models_footer(&mut app, 100),
        ["Agy 5h 82% wk 64%", "Agy Argon wk 93%"]
    );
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
        [
            "Agy 5h 82% wk 64%",
            "Agy Argon wk 93%",
            "Agy 3P 5h 15% wk 39%"
        ]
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
    assert_eq!(models_footer(&mut app, 100).len(), 3);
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
    assert_eq!(models_footer(&mut app, 100), ["Agy Argon wk 93%"]);
    app.refresh_tasks();
    assert_eq!(models_footer(&mut app, 100), ["Agy Argon wk 93%"]);
}

#[test]
fn antigravity_limits_unknown_model_stale_failure_and_reset() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_chat(&mut app, Some("Mystery Model"));
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
    app.agy_limits
        .finish(Err("workspace trust required".into()), 100);
    assert_eq!(models_footer(&mut app, 100), ["Agy unavailable"]);
    app.agy_limits.finish(Ok(snapshot()), 100);
    assert_eq!(models_footer(&mut app, 100).len(), 3);
    app.agy_limits.finish(Err("please sign in".into()), 210);
    assert!(models_footer(&mut app, 279).contains(&"Agy 5h 82% wk 64% stale".into()));
    assert!(models_footer(&mut app, 280).contains(&"Agy 5h reset wk 64% stale".into()));
    let lines = app
        .agy_limits
        .detail_rows(280)
        .into_iter()
        .filter_map(|r| match r {
            HarnessLimitsDetailRow::Text(s) => Some(s),
            _ => None,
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
    assert!(app.agy_limits.detail_rows(four_days_before_reset).iter().any(
        |row| matches!(row, HarnessLimitsDetailRow::Text(s) if s == "  weekly    64%  (resets in 4d)")
    ));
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
        .filter_map(|row| match row {
            HarnessLimitsDetailRow::Text(text) => Some(text),
            _ => None,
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
    select_chat(&mut app, Some("future model"));
    app.agy_limits
        .finish(Ok(snapshot()), OffsetDateTime::now_utc().unix_timestamp());
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log_tx)
            .unwrap()
    };
    for width in [33, 75, 150] {
        let text = render_to_text(&mut app, width, 14);
        let footer = text.lines().last().unwrap();
        if width == 33 {
            assert!(footer.contains("Agy +3"), "{footer}");
        }
        if width == 150 {
            assert!(footer.contains("Agy 5h 82% wk 64%"));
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
    sample.quota.remove("gemini-argon-wtu-weekly");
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
    assert!(render_to_text(&mut app, 150, 14).contains("Agy Argon unavailable"));
    app.footer_config.fields = vec![FooterField::HarnessLimits];
    app.footer_config.right_fields = vec![FooterField::WorkspacePath];
    let text = render_to_text(&mut app, 24, 14);
    assert!(text.lines().last().unwrap().starts_with("Agy +3"));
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
    assert!(render_to_text(&mut app, 120, 42).contains("did not report the Argon quota group"));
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
        LimitsView::Antigravity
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
