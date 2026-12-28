use super::*;

#[test]
fn antigravity_cards_reattach_to_detached_owner() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut tab = codex_session_stub("Gemini");
    tab.harness = InteractiveHarness::Antigravity;
    let session = tab.session_id;
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Gemini".into(),
        root,
        None,
        vec![],
        vec![],
        id,
    );
    record.id = session;
    app.add_interactive_session(record).unwrap();
    app.close_tab_by_id(id);
    assert!(app.pane_tree.pane_for_tab(id).is_none());
    assert!(codex_session_tab_ref(&app, id).status.is_running());
    app.refresh_tasks();
    app.open_interactive_session_card(session);
    assert_eq!(app.active_pane_tab_id(), Some(id));
}

#[test]
fn checkout_gate_abort_during_admission_records_explicit_stop() {
    let (_temp, root) = temp_git_root();
    let task = queued_recent_task(&root, "recovery", OffsetDateTime::UNIX_EPOCH);
    let store = ArtifactStore::open(&root, task.metadata.id).unwrap();
    super::super::scheduler::write_tui_launch_manifest(
        store.root(),
        &super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default()),
    )
    .unwrap();
    let mut app = test_app(root);
    let (key, _) = seed_active_task_tab(&mut app, "recovery");
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.task_id = Some(task.metadata.id);
    active.task_dir = Some(task.task_dir);
    active.phase = super::super::ActiveTaskPhase::Queued;
    active.live_answer_sender = Some(tokio::sync::mpsc::unbounded_channel().0);
    app.stop_queued_run(key).unwrap();
    let active = app.active_tasks.get(&key).unwrap();
    assert!(active.stop_requested);
    assert!(active.cancellation_token.is_cancelled());
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Deferred {
        task_key: key,
        reason: "Waiting for Git commit".into(),
    }));
    assert!(!app.active_tasks.contains_key(&key));
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Stopped);
    assert!(!crate::launch_manifest::tui_launch_manifest_path(store.root()).exists());
}

#[test]
fn checkout_gate_confirmed_stop_removes_hydrated_blocker() {
    let (_temp, root) = temp_git_root();
    let task = queued_recent_task(&root, "recovery", OffsetDateTime::UNIX_EPOCH);
    crate::checkout_gate::register(&root, &task.metadata).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let (key, _) = seed_active_task_tab(&mut app, "recovery");
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.task_id = Some(task.metadata.id);
    active.phase = super::super::ActiveTaskPhase::Queued;
    app.execute_confirmed(ConfirmAction::StopBlocker(task.metadata.id), &tx, &logs)
        .unwrap();
    assert!(!app.active_tasks.contains_key(&key));
}

#[test]
fn legacy_classifier_repair_usage_stays_on_legacy_filename() {
    use crate::artifacts::{
        AuxiliaryTranscript, ClassificationFilename, TranscriptRequest, TranscriptStatus,
    };
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("plan", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![dashboard_priced_step(
        "plan",
        Some(HarnessKind::Codex),
        "gpt-5.3-codex",
        StepUsageMetrics::default(),
    )];
    metadata.record_step_execution_start("plan", 1, now);
    let legacy = TranscriptRequest::Classification {
        invocation: 2,
        filename: ClassificationFilename::LegacyTranscript,
    };
    metadata.step_executions[0]
        .transcripts
        .push(AuxiliaryTranscript {
            request: legacy,
            status: TranscriptStatus::Completed,
        });
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut audits = Vec::new();
    for (index, (step, tokens)) in [
        ("plan", 1_000),
        ("plan_difficulty", 200),
        ("plan_difficulty", 300),
    ]
    .into_iter()
    .enumerate()
    {
        let mut audit = dashboard_harness_invocation_audit(
            step,
            1,
            HarnessInvocationStatus::Completed,
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read: tokens,
                ..Default::default()
            },
        );
        audit.invocation_index = index as u32 + 1;
        audits.push(audit);
    }
    store.write_harness_invocations("plan", &audits).unwrap();
    let execution = &metadata.step_executions[0];
    store
        .append_auxiliary_event(
            execution,
            legacy,
            &TranscriptEvent::agent("Saved legacy classification activity"),
        )
        .unwrap();
    app.refresh_tasks();
    let headers = &app.dashboard_task_projections[&metadata.id].transcripts;
    assert_eq!(headers["01-plan/transcript.md"].tokens.tokens_read, 1_000);
    assert_eq!(
        headers["01-plan/classification-transcript.md"]
            .tokens
            .tokens_read,
        500
    );
    assert_eq!(headers.len(), 2);
    assert!(!headers.contains_key("01-plan/classification.md"));
}

#[test]
fn speed_pickers_inherit_clear_and_downgrade_only_on_model_edits() {
    use crate::harness_adapters::CodexServiceTier;

    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles":{"quick":{"harness":"codex","codex_service_tier":"ultrafast"}},
            "roles":{"implement":"quick","plan":"quick","git":"quick"}
        }"#,
    );
    let (mut app, tx, _) = test_app_with_channels(root.clone());
    let click = |app: &mut TuiApp, hit: PopoverHit| {
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    };
    app.side_panel_visible = false;
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 80, 25);
    assert!(text.contains("UltraFast"), "{text}");
    let cell = settings_cell_hit(&app, 0, SettingsColumn::Speed);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        cell.area.x,
        cell.area.y,
    ));
    assert!(matches!(
        app.settings.popover,
        Some(SettingsPopover::Speed { selected: 2 })
    ));
    render_to_text(&mut app, 80, 25);
    let hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::SettingsSpeedEntry(2))
    });
    click(&mut app, hit);

    app.open_core_tab(MainView::Dashboard);
    let workflow = app.composer.workflow_id.clone();
    let entries = app.composer_workflow_title_menu_entries_for_step_id("plan");
    assert!(format!("{entries:?}").contains("Speed: UltraFast"));
    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: "plan".into(),
        selected: entries.len() - 1,
    });
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_composer_popover_key(enter);
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowSpeed { selected: 2, .. })
    ));
    let text = render_to_text(&mut app, 180, 25);
    assert!(text.contains("UltraFast (role default)"), "{text}");
    for index in [0, 2] {
        let hit = popover_hit(
            &app,
            |kind| matches!(kind, PopoverHitKind::ComposerWorkflowSpeedEntry(i) if *i == index),
        );
        click(&mut app, hit);
        assert_eq!(
            app.workflow_node_override(&workflow, "plan")
                .and_then(|node| node.codex_service_tier),
            (index == 0).then_some(CodexServiceTier::Standard)
        );
        render_to_text(&mut app, 180, 25);
    }
    app.composer.popover = None;
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.composer.interactive_preset = InteractivePreset::Default;
    let text = render_to_text(&mut app, 180, 25);
    assert!(text.contains("UltraFast"), "{text}");
    let chip = app
        .layout
        .composer_control_hits
        .iter()
        .find(|hit| hit.control == ComposerChip::Speed)
        .unwrap()
        .clone();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        chip.x_start,
        chip.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::Speed { selected: 2 })
    ));
    let text = render_to_text(&mut app, 180, 25);
    assert!(text.contains("UltraFast (role default)"), "{text}");
    let hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerSpeedEntry(1))
    });
    click(&mut app, hit);
    assert_eq!(
        app.composer.active_target_config().codex_service_tier,
        Some(CodexServiceTier::Fast)
    );
    app.composer.popover = Some(ComposerPopover::Speed { selected: 2 });
    app.handle_composer_popover_key(enter);
    assert_eq!(app.composer.active_target_config().codex_service_tier, None);
    let saved = fs::read(tui_config_path(&root)).unwrap();
    let mut catalog = HarnessCatalog::default();
    catalog
        .harnesses
        .entry(HarnessKind::Codex)
        .or_default()
        .models = vec![
        serde_json::from_value(json!({
            "value": "limited", "efforts": [], "is_default": true,
            "codex_fast": "supported", "codex_ultrafast": "unsupported"
        }))
        .unwrap(),
    ];
    app.handle_tui_message_with_sender(
        TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(CatalogRefresh {
            muse: None,
            fresh: vec![HarnessKind::Codex],
            catalog,
            warnings: Vec::new(),
            outcomes: Vec::new(),
            local_warnings: Vec::new(),
        })),
        &tx,
    );
    assert_eq!(saved, fs::read(tui_config_path(&root)).unwrap());
    assert_eq!(
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Default)
            .codex_service_tier,
        Some(CodexServiceTier::UltraFast)
    );
    app.composer.popover = Some(ComposerPopover::Model {
        value: "limited".into(),
        open_effort_after_selection: false,
        selected_preset: None,
    });
    app.handle_composer_popover_key(enter);
    assert_eq!(
        app.composer.active_target_config().codex_service_tier,
        Some(CodexServiceTier::Fast)
    );
    app.composer.popover = Some(ComposerPopover::Speed { selected: 2 });
    let text = render_to_text(&mut app, 180, 25);
    assert!(
        text.contains("UltraFast (role default) (unsupported by model)"),
        "{text}"
    );
    let hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerSpeedEntry(2))
    });
    click(&mut app, hit);
    assert_eq!(
        app.composer.active_target_config().codex_service_tier,
        Some(CodexServiceTier::Fast)
    );
    app.composer.mode = ComposerMode::Workflow;
    app.composer.popover = Some(ComposerPopover::WorkflowModel {
        step_id: "plan".into(),
        value: "limited".into(),
        selected_entry: None,
    });
    app.handle_composer_popover_key(enter);
    assert_eq!(
        app.workflow_node_override(&workflow, "plan")
            .and_then(|node| node.codex_service_tier),
        Some(CodexServiceTier::Fast)
    );
}

#[test]
fn clearing_model_checks_speed_against_inherited_and_catalog_models() {
    use crate::harness_adapters::CodexServiceTier;

    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles":{
                "git":{"harness":"codex","model":"old","codex_service_tier":"fast"},
                "plan":{"harness":"codex","model":"limited","codex_service_tier":"ultrafast"}
            },
            "roles":{"git":"git","plan":"plan"}
        }"#,
    );
    let (mut app, tx, log_tx) = test_app_with_channels(root);
    app.model_catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"basic","efforts":[],"is_default":true,"codex_fast":"unsupported"},
        {"value":"limited","efforts":[],"codex_fast":"supported","codex_ultrafast":"unsupported"}
    ]}}}))
    .unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let workflow = app.composer.workflow_id.clone();
    for model in ["old", ""] {
        app.composer.popover = Some(ComposerPopover::WorkflowModel {
            step_id: "plan".into(),
            value: model.into(),
            selected_entry: None,
        });
        app.handle_composer_popover_key(enter);
    }
    let step = app.workflow_node_override(&workflow, "plan").unwrap();
    assert_eq!(step.model, None);
    assert_eq!(step.codex_service_tier, Some(CodexServiceTier::Fast));

    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Role(0);
    app.settings.popover = Some(SettingsPopover::Model {
        value: String::new(),
        selected_entry: None,
    });
    app.handle_key(enter, &tx, &log_tx).unwrap();
    let git = app.effective_role_profile(HarnessRole::Git);
    assert_eq!(git.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(git.codex_service_tier, Some(CodexServiceTier::Fast));
}

#[test]
fn final_live_answer_restarts_idle_countdown() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.set_side_panel_visible(false);
    let (key, run) = running_step_task_for_idle_test(&mut app, &root, "answer timer");
    let task_id = run.metadata.id;
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_harness_question(
        &mut app,
        key,
        task_id,
        answer_tx,
        HarnessUserQuestion {
            explain: None,
            question: "Choose next.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::Clarification,
            restored_indices: Vec::new(),
        },
    );
    app.recent_tasks = vec![run];
    app.active_tasks.get_mut(&key).unwrap().last_activity_at =
        Some(OffsetDateTime::now_utc() - time::Duration::seconds(61));
    let before_answer = OffsetDateTime::now_utc();
    let text = render_to_text(&mut app, 120, 40);
    assert!(text.contains("Choose next."), "{text}");
    assert!(!text.contains("idle "), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "Continue");
    let active = app.active_tasks.get(&key).unwrap();
    assert!(active.pending_live_question.is_none());
    assert!(active.queued_live_questions.is_empty());
    assert!(
        active
            .last_activity_at
            .is_some_and(|last_activity| last_activity >= before_answer)
    );

    let text = render_to_text(&mut app, 120, 40);
    assert!(!text.contains("Choose next."), "{text}");
    assert!(!text.contains("idle "), "{text}");

    app.active_tasks.get_mut(&key).unwrap().last_activity_at =
        Some(OffsetDateTime::now_utc() - time::Duration::seconds(59));
    let debug = format!("{:?}", app.dashboard_cards());
    assert!(!debug.contains("idle "), "{debug}");
    app.active_tasks.get_mut(&key).unwrap().last_activity_at =
        Some(OffsetDateTime::now_utc() - time::Duration::seconds(62));
    let debug = format!("{:?}", app.dashboard_cards());
    assert!(debug.contains("idle "), "{debug}");
}

#[tokio::test]
async fn simultaneous_finishes_wait_for_a_fresh_projection() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    for workflow in ["first", "second"] {
        let (task_key, task_id) = seed_detached_active_task(&mut app, &root, workflow);
        write_task_with_id(&root, task_id, workflow, TaskStatus::Completed);
        app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id,
                status: TaskStatus::Completed,
                task_dir: task_root(&root, task_id),
            }),
        }));
    }
    assert_eq!(app.pending_finishes.len(), 2);
    assert!(app.active_tasks.is_empty());
    let mut snapshots = 0;
    while snapshots < 3 {
        let mut message = tokio::time::timeout(Duration::from_secs(20), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let mut retry = false;
        if let TuiMessage::Projection(TuiProjectionMessage::TaskDashboard { result, .. }) =
            &mut message
        {
            snapshots += 1;
            if snapshots == 2 {
                *result = Err("temporary read failure".into());
                retry = true;
            }
        }
        let sender = app.runtime_tx.clone().unwrap();
        let _guard = super::super::guarded_fs::forbid_io();
        app.handle_tui_message_with_sender(message, &sender);
        if snapshots < 3 {
            assert_eq!(app.pending_finishes.len(), 2);
            assert_eq!(app.active_task_slot_count(), 0);
            if retry {
                assert!(app.task_dashboard_projection.warning().is_some());
                app.request_workflow_refresh(false);
            }
        }
    }
    assert!(app.pending_finishes.is_empty());
    assert!(app.active_tasks.is_empty());
}

#[test]
fn refresh_tasks_does_not_recover_orphaned_running_metadata() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "orphan");

    app.refresh_tasks();

    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.status, TaskStatus::Running);
    assert_eq!(metadata.steps[0].status, StepStatus::Running);
}

#[test]
fn refresh_tasks_reuses_unchanged_cached_metadata_and_reparses_changed_metadata() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let changed_id = write_task_with_status(
        &root,
        "changed",
        TaskStatus::Completed,
        StepStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
    );
    let unchanged_id = write_task_with_status(
        &root,
        "unchanged",
        TaskStatus::Completed,
        StepStatus::Completed,
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    app.refresh_tasks();

    let unchanged_path = task_metadata_path(&task_root(&root, unchanged_id));
    app.recent_task_cache
        .entries
        .get_mut(&unchanged_path)
        .unwrap()
        .task
        .metadata
        .title = "cached unchanged".to_owned();
    let changed_path = task_metadata_path(&task_root(&root, changed_id));
    let mut changed_metadata: TaskMetadata = read_json(&changed_path).unwrap();
    changed_metadata.title = "changed metadata title with new length".to_owned();
    changed_metadata.updated_at = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(10);
    write_json(&changed_path, &changed_metadata).unwrap();

    app.refresh_tasks();

    assert_eq!(
        app.recent_task(changed_id).unwrap().metadata.title,
        "changed metadata title with new length"
    );
    assert_eq!(
        app.recent_task(unchanged_id).unwrap().metadata.title,
        "cached unchanged"
    );
}

#[test]
fn clean_tui_owner_drop_does_not_write_synthetic_crash_report() {
    let (_temp, root) = temp_root();
    let first = TuiOwnerLock::acquire(&root, &root)
        .owner
        .expect("first owner");
    drop(first);

    let second = TuiOwnerLock::acquire(&root, &root)
        .owner
        .expect("second owner");
    let crashes = forgra_root(&root).join("crashes");

    assert!(
        !crashes.exists() || fs::read_dir(&crashes).unwrap().next().is_none(),
        "clean owner replacement should not create a synthetic crash report"
    );
    drop(second);
}

#[test]
fn passive_actions_do_not_refresh_model_catalog_or_mutate_queue() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let item_id = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let (app_tx, _) = test_channels();
    let mut passive = test_app(root.clone());

    passive.start_model_catalog_refresh(&app_tx);
    assert!(!passive.model_catalog_pending);
    passive.refresh_queue_lightweight();
    passive.selected_queue_item = passive
        .queue_items
        .iter()
        .position(|item| item.id == item_id)
        .unwrap();
    passive.cancel_selected_queue_item();

    let item = QueueStore::new(root).read_item(item_id).unwrap();
    assert_eq!(item.status, QueueItemStatus::Pending);
    assert!(
        passive
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI"))
    );
}

#[test]
fn passive_confirmed_actions_do_not_mutate_storage() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "passive apply");
    let (app_tx, log_tx) = test_channels();
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());

    for action in [
        ConfirmAction::ApplyFinal { task_id },
        ConfirmAction::PruneIdleWorktrees,
        ConfirmAction::QuitAfterAbortAllTasks,
    ] {
        passive.error_message = None;
        assert!(!passive.execute_confirmed(action, &app_tx, &log_tx).unwrap());
        assert_passive_error(&passive);
    }

    assert!(QueueStore::new(root).list_items().unwrap().is_empty());
    assert!(!passive.worktree_prune_pending);
}

#[test]
fn refresh_tasks_quarantines_corrupt_metadata_and_keeps_valid_tasks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let valid_id = write_task_with_status(
        &root,
        "valid task",
        TaskStatus::Completed,
        StepStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
    );
    let corrupt_id = uuid::Uuid::new_v4();
    let corrupt_task_dir = task_root(&root, corrupt_id);
    fs::create_dir_all(&corrupt_task_dir).unwrap();
    let corrupt_metadata_path = task_metadata_path(&corrupt_task_dir);
    fs::write(&corrupt_metadata_path, "{").unwrap();

    app.refresh_tasks();

    assert!(app.recent_task(valid_id).is_some());
    assert!(app.recent_task(corrupt_id).is_none());
    assert!(!corrupt_metadata_path.exists());
    assert!(
        fs::read_dir(corrupt_task_dir.join(".corrupt"))
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("task.json.") && name.ends_with(".corrupt")))
    );
}

#[tokio::test]
async fn fix_blocked_card_rebuilds_resume_and_projects_local_report_after_restart() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    let runner = TaskRunner::new(
        crate::workflows::built_in_registry().unwrap(),
        HarnessAdapterMap::real(),
    );
    let outcome = runner
        .prepare_start_with_options(
            "plan_implement_review",
            WorkflowInput {
                user_prompt: "saved workflow".into(),
                target: root.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskOptions::default(),
        )
        .unwrap();
    let id = outcome.task_id;
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut m = store.read_metadata().unwrap();
    store.set_task_status(&mut m, TaskStatus::Blocked).unwrap();
    app.refresh_tasks();
    assert!(!app.dashboard_task_card_resume_action_available(app.recent_task(id).unwrap()));
    let origin = crate::diagnostic::Origin::workflow(&m).unwrap();
    // A workflow investigation that was already in progress before the UI change.
    let attempt = runner
        .prepare_start_with_options(
            "ask",
            m.input.clone().unwrap(),
            1,
            TaskOptions::for_diagnostic(origin),
        )
        .unwrap()
        .task_id;
    let ask = ArtifactStore::open(&root, attempt).unwrap();
    crate::artifacts::write_json(ask.root().join("fix-source.json"), &(origin, m.updated_at))
        .unwrap();
    seed_active_task_for_finished_task(&mut app, attempt, ask.root().to_owned());
    let mut diagnostic = ask.read_metadata().unwrap();
    diagnostic.step_mut("ask").unwrap().attempts = 1;
    diagnostic.step_mut("ask").unwrap().status = StepStatus::Failed;
    diagnostic.record_step_execution_start("ask", 1, OffsetDateTime::now_utc());
    diagnostic.step_executions.last_mut().unwrap().completed_at = Some(OffsetDateTime::now_utc());
    ask.replace_metadata(&diagnostic).unwrap();
    ask.set_task_status(&mut diagnostic, TaskStatus::Failed)
        .unwrap();
    for stage in ["Fixing", "Verifying"] {
        let active = app
            .active_tasks
            .values_mut()
            .find(|a| a.task_id == Some(attempt))
            .unwrap();
        active.fix_progress = Some((id, stage));
        app.refresh_tasks();
        assert_eq!(app.dashboard_task_projections[&id].fix_status, Some(stage));
    }
    crate::task_runner::fix::finish(
        &root,
        attempt,
        origin,
        &m.target,
        &TaskControl::default(),
        |_| {},
        &|_| panic!("Unexpected approval"),
    )
    .await
    .unwrap();
    drop(app);
    let mut app = test_app(root.clone());
    app.refresh_tasks();
    let run = app.recent_task(id).unwrap();
    assert_eq!(run.metadata.status, TaskStatus::Blocked);
    assert!(app.dashboard_task_card_resume_action_available(run));
    assert!(task_output_entries(run, &BTreeSet::new()).iter().any(|entry| {
        matches!(entry, TaskOutputEntry::File { path, .. } if path == &format!("fix-{attempt}.md"))
    }));
    app.enqueue_completion_result_dialog_for_task(attempt);
    show_dashboard_for_modal(&mut app);
    app.reveal_pending_modal_dialogs();
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [60, 60, 120, 120] {
        let frame = render_to_text(&mut app, width, 36);
        assert!(frame.contains("Ready to resume"), "{frame}");
        assert!(frame.contains("[ Ask follow-up ]"), "{frame}");
        assert!(!frame.contains("Try Again") && !frame.contains("Shift+F"));
    }
    drop(_guard);
    let key = super::super::ask_chat::AskKey {
        task: attempt,
        sequence: diagnostic.step_executions.last().unwrap().sequence,
    };
    key.validated_task(&root).unwrap();
    let report = key.answer(&ask).unwrap();
    assert!(report.contains("Ready to resume"));
    assert!(report.starts_with("Ask follow-up (read-only) | Esc Close"));
    assert!(!report.contains("trying again"));
    assert_eq!(ask.read_metadata().unwrap().status, TaskStatus::Failed);
    let mut options = HarnessOptions::default();
    key.apply_approval(&root, InteractiveHarness::Codex, &mut options)
        .unwrap();
    assert_eq!(options.codex_sandbox, Some(CodexSandboxMode::ReadOnly));
}

#[tokio::test]
async fn fix_interrupted_repair_is_reported_once_and_missing_source_copy_is_retried()
-> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let (source, _) = write_step_error_task(
        &root,
        "test",
        TaskStatus::Failed,
        &[("implement", Some("failed"))],
    );
    let store = ArtifactStore::open(&root, source)?;
    let m = store.read_metadata()?;
    let origin = crate::diagnostic::Origin::workflow(&m).unwrap();
    let attempt = crate::task_runner::fix::local_attempt(
        &root,
        WorkflowInput {
            user_prompt: "Fix".into(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        &TaskOptions::for_diagnostic(origin),
        &anyhow::anyhow!("Explain unavailable"),
    )?
    .task_id;
    let ask = ArtifactStore::open(&root, attempt)?;
    crate::artifacts::write_json(ask.root().join("fix-source.json"), &(origin, m.updated_at))?;
    crate::artifacts::write_atomic_text(ask.root().join("fix-repair.md"), "saved evidence")?;
    let lock = ask.acquire_execution_lock()?;
    assert_eq!(origin.pending(&root)?, Some(attempt));
    assert_eq!(recover_running_tasks_on_startup(&root)?, 0);
    drop(lock);
    let mut finishes = Vec::new();
    assert_eq!(recover_startup_tasks(&root, &mut finishes, &[])?, 1);
    assert_eq!(finishes[0].task_id, attempt);
    assert_eq!(origin.pending(&root)?, None);
    let report = fs::read_to_string(ask.root().join(crate::task_runner::fix::REPORT))?;
    assert!(report.contains("interrupted") && report.contains("saved evidence"));
    assert!(report.contains("before choosing Resume."));
    assert!(!report.contains("Try Again"));
    let copy = store.root().join(format!("fix-{attempt}.md"));
    assert_eq!(fs::read_to_string(&copy)?, report);
    fs::remove_file(&copy)?;
    crate::task_runner::fix::finish(
        &root,
        attempt,
        origin,
        &root,
        &TaskControl::default(),
        |_| panic!("Unexpected retry"),
        &|_| panic!("Unexpected review"),
    )
    .await?;
    assert_eq!(fs::read_to_string(copy)?, report);
    assert_eq!(recover_running_tasks_on_startup(&root)?, 0);
    Ok(())
}

#[tokio::test]
async fn fix_invalid_owner_prompt_catalog_still_publishes_local_report() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let (mut app, tx, _) = test_app_with_channels(root.clone());
    let (source, _) = write_step_error_task(
        &root,
        "test",
        TaskStatus::Failed,
        &[("implement", Some("saved failure"))],
    );
    app.refresh_tasks();
    app.queue_items = vec![write_task_delivery_queue_item(
        &root,
        source,
        QueueItemStatus::Failed,
    )];
    let origin = app.queue_fix().unwrap();
    // Automation accepts uppercase IDs, but the prompt catalog rejects them.
    crate::artifacts::write_json(
        crate::artifacts::forgra_root(&root).join("config.json"),
        &serde_json::json!({"automation":{"rules":[{
            "id":"Daily",
            "trigger":{"type":"schedule","daily_at":"03:30"},
            "action":{"workflow_id":"ask","prompt_template":"At {{schedule.due_at}}"}
        }]}}),
    )?;
    assert!(crate::prompt_catalog::PromptCatalog::load_from_owner(&root).is_err());
    assert!(app.launch_fix(Some(origin), &tx), "{:?}", app.error_message);
    let report = app.completion_result_dialogs.back().unwrap();
    let text =
        fs::read_to_string(task_root(&root, source).join(format!("fix-{}.md", report.task_id)))?;
    assert!(
        text.contains("invalid prompt definition") && text.contains("saved failure"),
        "{text}"
    );
    Ok(())
}

#[tokio::test]
async fn fix_local_report_without_explain_execution_opens_read_only_follow_up() -> anyhow::Result<()>
{
    let (_temp, root) = temp_git_root();
    let (source, _) = write_step_error_task(
        &root,
        "test",
        TaskStatus::Failed,
        &[("implement", Some("failed"))],
    );
    let m = ArtifactStore::open(&root, source)?.read_metadata()?;
    let origin = crate::diagnostic::Origin::workflow(&m).unwrap();
    let input = WorkflowInput {
        user_prompt: "Fix failure".into(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    };
    let attempt = crate::task_runner::fix::local_attempt(
        &root,
        input,
        &TaskOptions::for_diagnostic(origin),
        &anyhow::anyhow!("Explain unavailable"),
    )?
    .task_id;
    crate::task_runner::fix::preparation_report(&root, attempt, &m, "local evidence")?;
    let ask = ArtifactStore::open(&root, attempt)?;
    assert!(ask.read_metadata()?.step_executions.is_empty());
    let path = ask.root().join(crate::task_runner::fix::REPORT);
    let copy = task_root(&root, source).join(format!("fix-{attempt}.md"));
    let saved = fs::read_to_string(&path)?;
    assert!(!saved.contains("try again"));
    let legacy = saved.replace("Review the blocker.", "Review the blocker and try again.");
    for file in [&path, &copy] {
        fs::write(file, &legacy)?;
    }
    let mut app = test_app(root.clone());
    app.enqueue_completion_result_dialog_for_task(attempt);
    show_dashboard_for_modal(&mut app);
    app.reveal_pending_modal_dialogs();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [26, 26, 140, 140] {
            let buffer = render_to_buffer(&mut app, width, 36);
            let frame = buffer_to_text(&buffer);
            assert!(
                !frame.contains("Retry") && !frame.contains("try again"),
                "{frame}"
            );
            assert_eq!(app.layout.completion_result_button_hits.len(), 2);
            let ask = completion_result_button_hit(&app, CompletionResultDialogButton::Continue);
            assert_button_focused(&buffer, &app, ask.area);
            completion_result_button_hit(&app, CompletionResultDialogButton::Close);
        }
    }
    assert_shift_f_inert(&mut app, attempt);
    assert!(matches!(
        &app.pending_completion_result_dialog().unwrap().result,
        CompletionResult::Markdown(report) if report == &saved
    ));
    for file in [&path, &copy] {
        let preview = app.task_artifact_preview(1, file, Rect::new(0, 0, 120, 32));
        let text = preview.text.to_string();
        assert!(
            text.contains("local evidence") && !text.contains("try again"),
            "{text}"
        );
    }
    let (tx, logs) = test_channels();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    let key = app.focused_ask().expect("local follow-up");
    app.refresh_tasks();
    assert!(app.asks_for_task(attempt).any(|r| r.live_tab_id.is_some()));
    assert_eq!(key.answer(&ask)?, legacy);
    assert_eq!(fs::read_to_string(copy)?, legacy);
    let frame = render_to_text(&mut app, 140, 40);
    assert!(
        frame.contains("local evidence") && !frame.contains("try again"),
        "{frame}"
    );
    let mut options = HarnessOptions::default();
    key.apply_approval(&root, InteractiveHarness::Codex, &mut options)?;
    assert_eq!(options.codex_sandbox, Some(CodexSandboxMode::ReadOnly));
    Ok(())
}

#[test]
fn fix_legacy_retry_hints_are_hidden_only_in_generated_positions() {
    use super::super::fix::hide_legacy_workflow_retry;

    let actions = "Shift+F Try Again | Ask follow-up (read-only) | Esc Close";
    let interrupted = "Fix was interrupted during repair or verification. The result is uncertain. No request was resent. Review the saved task and any pending approval before choosing Resume or Try Again.";
    let fallback = "Explain was unavailable. The root cause is uncertain. Review the recorded evidence before trying again.";
    for newline in ["\n", "\r\n"] {
        let evidence = format!(
            "## Failure and supporting evidence\n\n{actions}\n{interrupted}\n{fallback}\nTry Again"
        );
        let mut report = format!("{actions}\n\n# Fix investigation for task\n\n{evidence}\n\n## Likely cause and remaining blockers\n\n{fallback}").replace('\n', newline);
        hide_legacy_workflow_retry(&mut report);
        assert_eq!(report, format!("Ask follow-up (read-only) | Esc Close\n\n# Fix investigation for task\n\n{evidence}\n\n## Likely cause and remaining blockers\n\nExplain was unavailable. The root cause is uncertain. Review the recorded evidence.").replace('\n', newline));
        let mut report = format!("# Fix investigation for task\n\n{interrupted}\n\n{evidence}")
            .replace('\n', newline);
        let expected = report.replacen("Resume or Try Again.", "Resume.", 1);
        hide_legacy_workflow_retry(&mut report);
        assert_eq!(report, expected);
    }
}

#[test]
fn fix_direct_blocker_and_stale_checkout_projection() {
    let (_temp, root) = temp_git_root();
    let (id, _) = write_step_error_task(
        &root,
        "upstream",
        TaskStatus::Failed,
        &[(
            "tests",
            Some(r#"compiler failed {"token":"verysecretvalue"}"#),
        )],
    );
    let blocker = ArtifactStore::open(&root, id)
        .unwrap()
        .read_metadata()
        .unwrap();
    crate::checkout_gate::register(&root, &blocker).unwrap();
    let mut source = TaskMetadata::new("downstream", root.clone(), None, TaskKind::Workflow, 1);
    source.status = TaskStatus::Blocked;
    source.depends_on.push(id);
    let source_store = ArtifactStore::create(&root, &source).unwrap();
    crate::task_dependencies::populate_dependency_blocker(&root, &mut source);
    let text = crate::diagnostic::evidence(&root, &source, None);
    assert!(text.contains("compiler failed"));
    assert!(!text.contains("verysecretvalue"));
    let mut options = TaskOptions::default();
    let origin = crate::diagnostic::Origin::workflow(&source).unwrap();
    assert_eq!(origin.blocker, Some(id));
    origin.validate(&root, &root).unwrap();
    source.updated_at += time::Duration::seconds(1);
    source_store.replace_metadata(&source).unwrap();
    assert_eq!(crate::diagnostic::Origin::workflow(&source), Some(origin));
    options.diagnostic = Some(origin);
    let (task, _) = crate::launch_manifest::prepare_triggered_workflow_launch(
        &root,
        "ask",
        WorkflowInput {
            user_prompt: "Why?".into(),
            target: root.clone(),
            input: None,
            image_attachments: vec![],
        },
        1,
        options,
    )
    .unwrap();
    let store = ArtifactStore::open(&root, task.task_id).unwrap();
    let mut ask = store.read_metadata().unwrap();
    let mut projection = crate::checkout_gate::Projection::default();
    assert_eq!(projection.wait(&root, &ask), None);
    assert_eq!(origin.pending(&root).unwrap(), Some(task.task_id));
    let (other, _) = write_step_error_task(
        &root,
        "unrelated",
        TaskStatus::Failed,
        &[("test", Some("failed"))],
    );
    let unrelated = ArtifactStore::open(&root, other)
        .unwrap()
        .read_metadata()
        .unwrap();
    crate::checkout_gate::register(&root, &unrelated).unwrap();
    assert_eq!(projection.wait(&root, &ask), None);
    crate::checkout_gate::admit(&store, &ask, &TaskControl::default()).unwrap();
    assert_eq!(
        crate::checkout_gate::Projection::default().wait(&root, &ask),
        None
    );
    for status in [
        TaskStatus::Stopped,
        TaskStatus::Blocked,
        TaskStatus::Failed,
        TaskStatus::Completed,
    ] {
        ask.status = status;
        store.replace_metadata(&ask).unwrap();
        assert!(crate::diagnostic::Origin::workflow(&ask).is_none());
        assert_eq!(origin.pending(&root).unwrap(), None);
    }
}

#[test]
fn fix_failed_test_evidence_and_new_execution() {
    let (_temp, root) = temp_root();
    let (id, _) = write_step_error_task(
        &root,
        "tests",
        TaskStatus::Failed,
        &[("tests", Some("failed"))],
    );
    let store = ArtifactStore::open(&root, id).unwrap();
    let result = json!({
        "passed": false,
        "summary": "failed",
        "commands": [{
            "command": ["cargo","test","--token","private-value"],
            "success": false,
            "status_code": 101,
            "stderr": "compiler failed"
        }]
    });
    store.write_artifact("tests", &result, &json!({})).unwrap();
    let mut m = store.read_metadata().unwrap();
    let text = crate::diagnostic::evidence(&root, &m, None);
    assert!(
        text.contains("cargo") && text.contains("101") && text.contains("compiler failed"),
        "{text}"
    );
    assert!(!text.contains("private-value") && !text.contains("tests transcript"));
    let previous = crate::diagnostic::Origin::workflow(&m).unwrap();
    m.record_step_execution_start("tests", 2, OffsetDateTime::now_utc());
    assert_ne!(crate::diagnostic::Origin::workflow(&m), Some(previous));
    for status in [
        TaskStatus::Stopped,
        TaskStatus::WaitingForUser,
        TaskStatus::WaitingForDependencies,
        TaskStatus::Completed,
    ] {
        m.status = status;
        assert!(crate::diagnostic::Origin::workflow(&m).is_none());
    }
}

fn assert_shift_f_inert(app: &mut TuiApp, task: uuid::Uuid) {
    let (tx, logs) = test_channels();
    app.focus_pane = FocusPane::Main;
    let status = app.status_message.clone();
    for key in [
        shift_key(KeyCode::Char('F')),
        shift_key(KeyCode::Char('f')),
        KeyEvent::new(KeyCode::Char('F'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &tx, &logs).unwrap();
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        assert_eq!(app.status_message, status);
        assert!(app.active_tasks.is_empty());
        assert!(!app.recent_task(task).unwrap().metadata.favorite);
    }
}

#[test]
fn fix_is_absent_from_failed_blocked_grouped_and_delivery_cards() {
    for (status, grouped, delivery) in [
        (TaskStatus::Failed, false, false),
        (TaskStatus::Blocked, false, false),
        (TaskStatus::Failed, true, false),
        (TaskStatus::Failed, true, true),
        (TaskStatus::Completed, false, true),
    ] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        app.set_side_panel_visible(false);
        app.recent_tasks = if grouped {
            let (parent, first, second) =
                dashboard_subtask_group_tasks(&root, status, TaskStatus::Completed, status);
            vec![parent, first, second]
        } else {
            vec![persist_dashboard_recent_task(
                &root,
                dashboard_recent_task(&root, "test", status),
            )]
        };
        let id = app.recent_tasks[0].metadata.id;
        if delivery {
            app.queue_items = vec![write_task_delivery_queue_item(
                &root,
                id,
                QueueItemStatus::Conflict,
            )];
        }
        project_fixture_tasks(&mut app);
        app.selected_task_card = Some(TaskCardSelection::Recent(id));
        assert_cards_without_fix(&mut app, TaskDetailHitScope::Dashboard);
        assert_shift_f_inert(&mut app, id);
        drive_core_tab_key(
            &mut app,
            MainView::Dashboard,
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
            &test_channels().0,
        );
        assert!(app.recent_task(id).unwrap().metadata.favorite);
    }
}

fn assert_cards_without_fix(app: &mut TuiApp, scope: TaskDetailHitScope) {
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [55, 55, 140, 140] {
        let frame = render_to_text(app, width, 36);
        assert!(!frame.contains("Fix"), "{frame}");
        let actions: Vec<_> = app
            .layout
            .main_content_hits
            .iter()
            .filter_map(|hit| {
                if let MainContentHitKind::DashboardAction { action, .. } = hit.kind
                    && hit.scope == scope
                {
                    Some(action)
                } else {
                    None
                }
            })
            .collect();
        assert!(actions.contains(&DashboardCardAction::Cleanup), "{frame}");
        assert!(
            actions.iter().all(|action| matches!(
                action,
                DashboardCardAction::Favorite(_)
                    | DashboardCardAction::Resume
                    | DashboardCardAction::Queue
                    | DashboardCardAction::Cleanup
            )),
            "{actions:?}"
        );
    }
}

#[test]
fn fix_is_absent_from_step_failure_and_its_old_mouse_target() {
    let (_temp, root) = temp_root();
    let (id, _) = write_step_error_task(
        &root,
        "test",
        TaskStatus::Failed,
        &[("implement", Some("failure"))],
    );
    let mut app = test_app(root);
    app.enqueue_step_failure_dialog_for_task(id);
    show_dashboard_for_modal(&mut app);
    app.reveal_pending_modal_dialogs();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [48, 48, 140, 140] {
            let frame = render_to_text(&mut app, width, 32);
            assert!(!frame.contains("Fix"), "{frame}");
            assert_eq!(app.layout.step_failure_button_hits.len(), 2);
            step_failure_button_hit(&app, StepFailureDialogButton::OpenRun);
            step_failure_button_hit(&app, StepFailureDialogButton::Dismiss);
        }
    }
    assert_shift_f_inert(&mut app, id);
    let body = app
        .layout
        .step_failure_body_hit
        .as_ref()
        .unwrap()
        .content_area;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        body.right() - 9,
        body.y - 1,
    ));
    assert!(app.pending_step_failure_dialog().is_some());
    assert!(app.active_tasks.is_empty());
    assert!(app.error_message.is_none());
}

#[test]
fn fix_queue_eligibility_and_evidence() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let run = persist_dashboard_recent_task(
        &root,
        dashboard_recent_task(&root, "fail", TaskStatus::Completed),
    );
    let mut item =
        write_task_delivery_queue_item(&root, run.metadata.id, QueueItemStatus::Conflict);
    item.ai_conflict_recovery_conflicted_paths
        .push("lib.rs".into());
    assert!(crate::diagnostic::evidence(&root, &run.metadata, Some(&item)).contains("lib.rs"));
    let mut push = item.clone();
    push.kind = QueueItemKind::RemotePush {
        task_id: run.metadata.id,
        apply_item_id: item.id,
        target: serde_json::from_value(
            serde_json::json!({"commit":"abc","source_ref":"refs/heads/main"}),
        )
        .unwrap(),
    };
    assert!(
        crate::diagnostic::evidence(&root, &run.metadata, Some(&push))
            .contains("push failed after commit")
    );
    app.recent_tasks = vec![run];
    app.recent_tasks[0].metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    app.queue_items = vec![push];
    app.open_core_tab(MainView::ArchivedTasks);
    let id = app.recent_tasks[0].metadata.id;
    app.archived_task_card = Some(TaskCardSelection::Recent(id));
    assert_cards_without_fix(&mut app, TaskDetailHitScope::ArchivedTasks);
    assert_shift_f_inert(&mut app, id);
    drive_core_tab_key(
        &mut app,
        MainView::ArchivedTasks,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &test_channels().0,
    );
    assert!(app.recent_task(id).unwrap().metadata.favorite);
    app.open_core_tab(MainView::Queue);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [80, 140, 140] {
            let text = render_to_text(&mut app, width, 32);
            assert!(text.contains("[ F Fix ]"), "{text}");
        }
    }
    let mut publication = item.clone();
    publication.phase = QueuePhase::RunningGit;
    publication.error = Some("git push failed: rejected".into());
    let snapshot = |item: &QueueItem| {
        crate::diagnostic::evidence(&root, &app.recent_tasks[0].metadata, Some(item))
    };
    assert!(snapshot(&publication).contains("push failed after commit"));
    publication.phase = QueuePhase::Committing;
    publication.error = Some("saving metadata failed".into());
    assert!(!snapshot(&publication).contains("Commit failed"));
    publication.error = Some("replay failed: git commit failed; staged state is preserved".into());
    assert!(snapshot(&publication).contains("Commit failed"));
    let mut newer = item.clone();
    newer.id = uuid::Uuid::new_v4();
    newer.created_at += time::Duration::seconds(1);
    newer.status = QueueItemStatus::Succeeded;
    QueueStore::new(root.clone()).write_item(&newer).unwrap();
    app.queue_items = vec![item, newer];
    let old = app.queue_fix().unwrap();
    old.validate(&root, &root).unwrap();
    let retried = update_task_delivery_queue_item_status(
        &root,
        old.item.unwrap(),
        QueueItemStatus::Succeeded,
    );
    assert!(old.validate(&root, &root).is_err());
    assert_eq!(retried.status, QueueItemStatus::Succeeded);
    for status in [
        QueueItemStatus::Failed,
        QueueItemStatus::Conflict,
        QueueItemStatus::Blocked,
        QueueItemStatus::Interrupted,
    ] {
        app.queue_items[0].status = status;
        assert!(app.queue_fix().is_some());
    }
    for status in [
        QueueItemStatus::Succeeded,
        QueueItemStatus::ConfirmationRequired,
        QueueItemStatus::WaitingForUser,
    ] {
        app.queue_items[0].status = status;
        assert!(app.queue_fix().is_none());
    }
}

#[tokio::test]
async fn fix_queue_report_opens_original_item_and_retries_by_key_and_mouse() -> anyhow::Result<()> {
    use CompletionResultDialogButton::{Close, Continue, OpenQueue, TryAgain};
    for mouse_input in [false, true] {
        let (_temp, root) = temp_git_root();
        let (source, _) = write_step_error_task(
            &root,
            "test",
            TaskStatus::Failed,
            &[("implement", Some("failure"))],
        );
        let m = ArtifactStore::open(&root, source)?.read_metadata()?;
        let item = write_task_delivery_queue_item(&root, source, QueueItemStatus::Failed);
        let origin = crate::diagnostic::Origin::delivery(&m, std::slice::from_ref(&item)).unwrap();
        let attempt = crate::task_runner::fix::local_attempt(
            &root,
            m.input.clone().unwrap(),
            &TaskOptions::for_diagnostic(origin),
            &anyhow::anyhow!("Explain unavailable"),
        )?;
        crate::artifacts::write_json(
            attempt.task_dir.join("fix-source.json"),
            &(origin, m.updated_at),
        )?;
        crate::task_runner::fix::finish(
            &root,
            attempt.task_id,
            origin,
            &root,
            &TaskControl::default(),
            |_| panic!("Unexpected workflow repair"),
            &|_| panic!("Unexpected approval"),
        )
        .await?;
        let path = attempt.task_dir.join(crate::task_runner::fix::REPORT);
        let saved = fs::read_to_string(&path)?;
        assert!(saved.starts_with("Shift+F Try Again | Q Open Queue"));
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.max_active_tasks = 0;
        for action in [OpenQueue, TryAgain] {
            app.enqueue_completion_result_dialog_for_task(attempt.task_id);
            show_dashboard_for_modal(&mut app);
            app.reveal_pending_modal_dialogs();
            assert!(matches!(
                &app.pending_completion_result_dialog().unwrap().result,
                CompletionResult::Markdown(report) if report == &saved
            ));
            {
                let _guard = super::super::guarded_fs::forbid_io();
                for width in [42, 42, 140, 140] {
                    let frame = render_to_text(&mut app, width, 36);
                    let buttons: Vec<_> = app
                        .layout
                        .completion_result_button_hits
                        .iter()
                        .map(|h| h.button)
                        .collect();
                    assert_eq!(buttons, [TryAgain, Continue, OpenQueue, Close], "{frame}");
                    assert!(
                        frame.contains(if width == 42 {
                            "Retry"
                        } else {
                            "[ Try Again ]"
                        }),
                        "{frame}"
                    );
                }
            }
            if mouse_input {
                let area = completion_result_button_hit(&app, action).area;
                app.runtime_tx = Some(tx.clone());
                app.handle_mouse_event_with_channels(
                    mouse(MouseEventKind::Down(MouseButton::Left), area.x, area.y),
                    &tx,
                    &logs,
                )?;
                app.runtime_tx = None;
            } else {
                app.handle_key(
                    shift_key(KeyCode::Char(if action == OpenQueue { 'Q' } else { 'f' })),
                    &tx,
                    &logs,
                )?;
            }
            assert!(
                app.pending_completion_result_dialog().is_none(),
                "{:?}",
                app.error_message
            );
            if action == OpenQueue {
                assert_eq!(app.active_core_view(), Some(MainView::Queue));
                assert_eq!(app.queue_items[app.selected_queue_item].id, item.id);
                assert!(origin.pending(&root)?.is_none());
            }
        }
        assert_ne!(
            origin.pending(&root)?.expect("new investigation"),
            attempt.task_id
        );
        assert_eq!(fs::read_to_string(path)?, saved);
    }
    Ok(())
}

#[test]
fn adaptive_failure_grows_rewraps_and_shrinks_on_content_change() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.step_failure_dialogs.push_back(StepFailureDialog {
        task_id: uuid::Uuid::new_v4(),
        task_title: "Build".into(),
        step_id: "build".into(),
        reason: "short line\n".repeat(100),
        additional_error_count: 0,
        body_scroll: 0,
    });
    show_dashboard_for_modal(&mut app);
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 200, 60);
    let hit = app.layout.step_failure_body_hit.as_ref().unwrap();
    assert_eq!(
        (
            hit.dialog_area.width,
            hit.dialog_area.height,
            hit.viewport_height
        ),
        (52, 54, 47)
    );
    app.step_failure_dialogs.front_mut().unwrap().body_scroll = 25;
    render_to_buffer(&mut app, 200, 60);
    render_to_buffer(&mut app, 200, 130);
    let hit = app.layout.step_failure_body_hit.as_ref().unwrap();
    assert_eq!(hit.dialog_area.width, 180);
    assert_eq!(hit.scroll, 0);
    render_to_buffer(&mut app, 200, 60);
    assert_eq!(
        app.layout.step_failure_body_hit.as_ref().unwrap().scroll,
        25
    );

    // Rewrapping a paragraph entirely below the fold reveals nothing.
    app.step_failure_dialogs.front_mut().unwrap().reason += &"word ".repeat(500);
    render_to_buffer(&mut app, 200, 60);
    let hit = app.layout.step_failure_body_hit.as_ref().unwrap();
    assert_eq!(hit.dialog_area.width, 110);
    app.step_failure_dialogs.front_mut().unwrap().reason =
        "wide paragraph with unicode 界 ".repeat(500);
    render_to_buffer(&mut app, 200, 60);
    assert_eq!(
        app.layout
            .step_failure_body_hit
            .as_ref()
            .unwrap()
            .dialog_area
            .width,
        180
    );
    app.step_failure_dialogs.front_mut().unwrap().reason = "short".into();
    render_to_buffer(&mut app, 200, 60);
    let hit = app.layout.step_failure_body_hit.as_ref().unwrap();
    assert_eq!(
        (
            hit.dialog_area.width,
            hit.dialog_area.height,
            hit.max_scroll
        ),
        (52, 8, 0)
    );
    for (w, h) in [(4, 2), (4, 5), (1, 3)] {
        render_to_buffer(&mut app, w, h);
        assert!(app.layout.step_failure_body_hit.is_none());
    }
}

#[test]
fn current_directory_target_is_prefilled() {
    let (_temp, root) = temp_root();
    let app = test_app(root.clone());

    assert_eq!(app.base_dir, root);
    assert_eq!(app.target_input, root.to_string());
}

#[test]
fn resumed_v3_step_hydrates_before_new_semantic_events_without_hex_or_duplication() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    write_json(store.metadata_path(), &run.metadata).unwrap();
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let persisted = "persisted answer\n";
    let transcript = encoded_transcript(&TranscriptEvent::agent(persisted));
    write_test_execution_transcript(&store, "plan", &transcript);
    let transcript_path = store.attempt_transcript_artifact_path("plan", 1);
    let resumed_event = TranscriptEvent::agent("new resumed answer");
    fs::write(
        &transcript_path,
        format!("{transcript}{}", encoded_transcript(&resumed_event)),
    )
    .unwrap();
    let replay_run = run.clone();

    let mut app = test_app(root);
    write_json(store.metadata_path(), &replay_run.metadata).unwrap();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    app.handle_task_event(
        task_key,
        TaskEvent::StepStarted {
            task_id: replay_run.metadata.id,
            step_id: "plan".to_owned(),
            worktree: None,
            transcript_path: Some(transcript_path.clone()),
            transcript_boundary: transcript.len() as u64,
        },
    );
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "plan".to_owned(),
                event: resumed_event,
            },
        ),
    );

    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(active.semantic_transcript.events().len(), 1);
    assert_eq!(
        active.semantic_transcript.events()[0].body(),
        "persisted answer\nnew resumed answer"
    );
    let live = render_to_text(&mut app, 120, 24);
    assert_eq!(live.matches("persisted answer").count(), 1, "{live}");
    assert_eq!(live.matches("new resumed answer").count(), 1, "{live}");
    assert!(!live.contains("forgra:transcript"), "{live}");
    assert!(!live.contains("706572736973746564"), "{live}");

    let file_len = fs::metadata(&transcript_path).unwrap().len();
    let replay = String::from_utf8(task_transcript_replay_bytes(
        &replay_run,
        &transcript_path,
        file_len,
    ))
    .unwrap();
    let copied = read_copyable_artifact_text(&transcript_path).unwrap();
    assert!(replay.contains("persisted answer"), "{replay}");
    assert!(copied.contains("persisted answer"), "{copied}");
    assert!(!replay.contains("forgra:transcript"), "{replay}");
    assert!(!copied.contains("forgra:transcript"), "{copied}");
    assert!(!replay.contains("706572736973746564"), "{replay}");
    assert!(!copied.contains("706572736973746564"), "{copied}");
}

#[test]
fn workflow_prompt_escape_cancels_delayed_answer_before_resume() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        uuid::Uuid::new_v4(),
        answer_tx,
        "Pick one.",
        ["First", "Second"]
            .map(|label| UserQuestionOption {
                label: label.into(),
                description: String::new(),
                recommended: false,
            })
            .to_vec(),
    );
    render_to_text(&mut app, 120, 40);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let deadline = app.pending_user_question_submission_deadline().unwrap();
    let mut converter = WindowsVtInputConverter::new();
    for byte in b"\x1b[27;193u" {
        for event in converter.parse_bytes(&[*byte], true) {
            handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
        }
    }
    assert!(app.pending_user_question_dialog().is_none());
    assert!(app.pending_user_question_submission.is_none());
    assert!(app.composer.prompt.is_empty());
    click_dashboard_resume(
        &mut app,
        TaskCardSelection::Active(task_key),
        &app_tx,
        &log_tx,
    );
    assert_eq!(app.user_question_state.as_ref().unwrap().selected_option, 1);
    assert!(
        !app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
            .unwrap()
    );
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn workflow_prompt_permissions_reopen_without_answering() {
    for kind in [
        HarnessQuestionKind::AcpPermission,
        HarnessQuestionKind::CodexAppServerApproval,
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let (task_key, _) = seed_active_task_tab(&mut app, "test");
        let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
        let mut question = "Allow this action?".to_owned();
        if kind.is_acp() {
            crate::acp::tag_question_request(&mut question);
        }
        seed_live_user_question(
            &mut app,
            task_key,
            uuid::Uuid::new_v4(),
            answer_tx,
            &question,
            vec![UserQuestionOption {
                label: "Allow once".into(),
                description: String::new(),
                recommended: false,
            }],
        );
        app.active_tasks
            .get_mut(&task_key)
            .unwrap()
            .pending_live_question
            .as_mut()
            .unwrap()
            .kind = kind;
        render_to_text(&mut app, 120, 40);
        app.handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.pending_user_question_dialog().is_none());
        click_dashboard_resume(
            &mut app,
            TaskCardSelection::Active(task_key),
            &app_tx,
            &log_tx,
        );
        assert_eq!(
            app.pending_user_question_dialog().unwrap().question,
            question
        );
        assert!(answer_rx.try_recv().is_err());
    }
}

#[test]
fn workflow_prompt_dismissal_tracks_each_numbered_request_across_refreshes() {
    let (_temp, root) = temp_root();
    let seed = |prompt| {
        waiting_question_task_with_id(
            &root,
            None,
            "ask",
            "confirm",
            prompt,
            UserQuestionPresentation::Question,
            OffsetDateTime::UNIX_EPOCH,
        )
    };
    let first = seed("First question?");
    let second = seed("Second question?");
    let id = first.metadata.id;
    let selection = TaskCardSelection::Recent(id);
    let store = ArtifactStore::open(&root, id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(selection);
    let dismiss = |app: &mut TuiApp| {
        app.handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        app.refresh_tasks();
        render_to_text(app, 120, 40);
    };
    assert!(render_to_text(&mut app, 120, 40).contains("First question?"));
    app.user_question_state
        .as_mut()
        .unwrap()
        .notes
        .insert_str_at_cursor("old draft");
    dismiss(&mut app);
    assert_eq!(
        app.pending_user_question_dialog().unwrap().task_id,
        second.metadata.id
    );
    dismiss(&mut app);
    assert!(app.pending_user_question_dialog().is_none());
    click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
    assert_eq!(
        app.user_question_state.as_ref().unwrap().notes.text,
        "old draft"
    );
    dismiss(&mut app);
    assert!(app.pending_user_question_dialog().is_none());

    let same_question: serde_json::Value =
        read_json(pending_question_path(&first, "confirm")).unwrap();
    store.write_question("confirm", &same_question).unwrap();
    app.refresh_tasks();
    assert!(render_to_text(&mut app, 120, 40).contains("First question?"));
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .notes
            .text
            .is_empty()
    );
    assert_eq!(app.pending_modal_dialog_count(), 1);
}

#[test]
fn explicit_empty_label_definitions_clear_defaults() {
    let config = parse_tui_config(r#"{"labels":[]}"#).unwrap();

    assert!(config.labels.is_empty());
}

#[test]
fn configured_role_harnesses_deduplicates_current_profiles() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "codex": { "harness": "codex" },
                "antigravity": { "harness": "antigravity" }
            },
            "roles": {
                "git": "antigravity",
                "plan": "codex",
                "implement": "antigravity"
            }
        }"#,
    );

    let (harnesses, warning) = configured_role_harnesses(&root);

    assert!(warning.is_none());
    assert_eq!(harnesses, [HarnessKind::Antigravity, HarnessKind::Codex]);
}

#[test]
fn rejected_codex_refresh_preserves_all_limit_consumers_and_cache() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached = cached_codex_limit_snapshot(
        now - time::Duration::minutes(5),
        Some((now + time::Duration::hours(1)).unix_timestamp()),
    );
    save_usage_limit_estimate_snapshot(&root, &cached).unwrap();
    let mut app = test_app(root.clone());
    app.harness_limits = vec![codex_available_limit_entry(
        67.0,
        21.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        Some((now + time::Duration::days(3)).unix_timestamp()),
    )];
    app.harness_limits_pending = true;
    app.harness_limits_last_refresh = Some(Instant::now() - Duration::from_secs(30));
    app.harness_limits_warning = Some("existing warning".to_owned());

    let old_entries = app.harness_limits.clone();
    let old_refresh = app.harness_limits_last_refresh;
    let old_warning = app.harness_limits_warning.clone();
    let old_snapshot = app.usage_limit_estimate_snapshot.clone();
    let old_footer = harness_limits_footer(&app.harness_limits, false);
    let old_overlay = harness_limits_detail_lines_at(
        &app.harness_limits,
        false,
        Some(Duration::from_secs(30)),
        app.harness_limits_warning.as_deref(),
        now.unix_timestamp(),
    );
    let old_scheduler_input = app.current_limit_estimates([], now);
    let cache_path = usage_limit_estimates_path(&root);
    let old_cache = fs::read(&cache_path).unwrap();

    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
        app.harness_limits_generation,
        HarnessLimitsRefresh {
            entries: None,
            warning: None,
        },
    )));

    let scheduler_input = app.current_limit_estimates([], now);
    assert!(!app.harness_limits_pending);
    assert_eq!(app.harness_limits, old_entries);
    assert_eq!(app.harness_limits_last_refresh, old_refresh);
    assert_eq!(app.harness_limits_warning, old_warning);
    assert_eq!(app.usage_limit_estimate_snapshot, old_snapshot);
    assert_eq!(
        harness_limits_footer(&app.harness_limits, false),
        old_footer
    );
    assert_eq!(
        harness_limits_detail_lines_at(
            &app.harness_limits,
            false,
            Some(Duration::from_secs(30)),
            app.harness_limits_warning.as_deref(),
            now.unix_timestamp(),
        ),
        old_overlay
    );
    assert_eq!(scheduler_input, old_scheduler_input);
    assert_eq!(fs::read(cache_path).unwrap(), old_cache);
}

#[test]
fn accepted_codex_refresh_reset_updates_all_limit_consumers_and_cache() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached = cached_codex_limit_snapshot(
        now - time::Duration::minutes(5),
        Some((now + time::Duration::hours(1)).unix_timestamp()),
    );
    save_usage_limit_estimate_snapshot(&root, &cached).unwrap();
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![completed_priced_limit_history_task(
        &root,
        "accepted-reset",
        now - time::Duration::minutes(10),
        1,
    )];
    app.harness_limits = vec![codex_available_limit_entry(
        67.0,
        21.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        Some((now + time::Duration::days(3)).unix_timestamp()),
    )];
    app.harness_limits_pending = true;
    app.harness_limits_last_refresh = Some(Instant::now() - Duration::from_secs(30));

    let old_refresh = app.harness_limits_last_refresh;
    let old_footer = harness_limits_footer(&app.harness_limits, false);
    let old_overlay = harness_limits_detail_lines_at(
        &app.harness_limits,
        false,
        Some(Duration::from_secs(30)),
        None,
        now.unix_timestamp(),
    );
    let old_cache = fs::read(usage_limit_estimates_path(&root)).unwrap();
    let accepted = vec![codex_available_limit_entry(
        3.0,
        2.0,
        Some((now + time::Duration::hours(4)).unix_timestamp()),
        Some((now + time::Duration::days(6)).unix_timestamp()),
    )];

    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
        app.harness_limits_generation,
        HarnessLimitsRefresh {
            entries: Some(accepted.clone()),
            warning: None,
        },
    )));

    let new_footer = harness_limits_footer(&app.harness_limits, false);
    let new_overlay = harness_limits_detail_lines_at(
        &app.harness_limits,
        false,
        Some(Duration::ZERO),
        None,
        now.unix_timestamp(),
    );
    let scheduler_input = app.current_limit_estimates([], OffsetDateTime::now_utc());
    assert!(!app.harness_limits_pending);
    assert_eq!(app.harness_limits, accepted);
    assert!(app.harness_limits_last_refresh > old_refresh);
    assert_ne!(new_footer, old_footer);
    assert_eq!(new_footer.unwrap().0, "Codex 5h 97% wk 98%");
    assert_ne!(new_overlay, old_overlay);
    assert!(
        new_overlay
            .iter()
            .any(|line| line.contains("5h      97% left"))
    );
    assert!(scheduler_input.is_empty());
    assert_eq!(app.chart_limit_allowances(now), Some([None, None]));
    assert_ne!(
        fs::read(usage_limit_estimates_path(&root)).unwrap(),
        old_cache
    );
}

#[test]
fn queued_blocked_card_shows_only_the_status_for_each_blocker() {
    let (_temp, root) = temp_root();
    let mut recovery = dashboard_recent_task(&root, "worktree recovery", TaskStatus::Blocked);
    recovery.metadata.worktree_recovery_error = Some("Saved checkout is locked".into());
    let mut failed = dashboard_recent_task(&root, "failed step", TaskStatus::Blocked);
    failed.metadata.steps[0].status = StepStatus::Failed;
    failed.metadata.steps[0].error = Some("Failed step reason".into());
    let mut blocked = dashboard_recent_task(&root, "blocked step", TaskStatus::Blocked);
    blocked.metadata.steps[0].status = StepStatus::Blocked;
    blocked.metadata.steps[0].error = Some("Blocked step reason".into());
    let mut dependency = dashboard_recent_task(&root, "dependency", TaskStatus::Blocked);
    dependency.metadata.dependency_blocker = Some("Prerequisite failed".into());

    let mut app = test_app(root);
    for mut run in [recovery, failed, blocked, dependency] {
        for (serial, expected) in [(false, "BLOCKED"), (true, "SERIAL BLOCKED")] {
            run.metadata.serial = serial;
            app.recent_tasks = vec![run.clone()];
            assert_eq!(
                app.dashboard_cards()[0].status,
                expected,
                "{}",
                run.metadata.workflow_id
            );
        }
    }
}

#[tokio::test]
async fn queued_launch_error_stops_queued_run_and_removes_manifest() {
    let (_temp, root) = temp_root();
    let run = queued_recent_task(&root, "workflow", OffsetDateTime::UNIX_EPOCH);
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::super::scheduler::write_tui_launch_manifest(&run.task_dir, &manifest).unwrap();

    let result = super::super::scheduler::execute_tui_launch_manifest(
        root.clone(),
        run.metadata.id,
        manifest,
        TaskControl::default(),
    )
    .await;

    assert!(result.is_err());
    let metadata: TaskMetadata = read_json(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert!(!super::super::scheduler::tui_launch_manifest_path(&run.task_dir).exists());
}

#[test]
fn harness_picker_filters_enabled_harnesses_but_keeps_current() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(forgra_root(&root)).unwrap();
    fs::write(
        crate::harness_config::config_path(&root),
        serde_json::to_string_pretty(&json!({
            "harnesses": { "enabled": ["antigravity"] },
            "harness_profiles": {
                "plan": { "harness": "codex" }
            },
            "roles": {
                "plan": "plan"
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let app = test_app(root);

    assert_eq!(
        app.harness_picker_entries(HarnessKind::Codex),
        vec![HarnessKind::Antigravity, HarnessKind::Codex]
    );
}

#[test]
fn multibyte_hex_color_value_is_rejected_without_panicking() {
    // A six-byte but non-ASCII hex body (e.g. "€€") passes a naive byte-length
    // check yet cannot be sliced on `&hex[0..2]` without splitting a char
    // boundary. Guard against the regression by asserting a clean error here.
    let error = parse_config_color("#\u{20ac}\u{20ac}")
        .unwrap_err()
        .to_string();
    assert!(error.contains("RRGGBB"), "unexpected error: {error}");

    let (_temp, root) = temp_root();
    write_tui_config(&root, "{\"colors\":{\"accent\":\"#\u{20ac}\u{20ac}\"}}");
    let (config, warning) = load_tui_config(&root);
    assert_eq!(config, TuiConfig::invalid_config_fallback());
    assert!(warning.unwrap().contains("invalid color value"));
}

#[test]
fn model_picker_labels_preserve_values_and_check_presets_for_collisions() {
    let model = HarnessModel {
        value: "gpt-5.5".to_owned(),
        display: Some("GPT 5.5".to_owned()),
        is_default: false,
        context_window_tokens: None,
        input_modalities: None,
        efforts: vec![],
        default_effort: None,
        codex_fast: CodexFastCapability::Unknown,
        codex_ultrafast: CodexFastCapability::Unknown,
    };
    let entries = picker_entries_for_models(HarnessKind::Codex, vec![model.clone()], []);
    assert_eq!(
        entries,
        [PickerEntry {
            label: "5.5".to_owned(),
            value: "gpt-5.5".to_owned(),
        }]
    );
    let entries = picker_entries_for_models(
        HarnessKind::Codex,
        vec![model],
        ["GPT 5.5".into(), "gpt-6.3-astra".into(), "gpt-5.5".into()],
    );
    assert_eq!(
        entries.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
        ["gpt-5.5", "GPT 5.5", "Astra 6.3"]
    );
    assert_eq!(matching_picker_entry("Astra 6.3", &entries), None);
    assert_eq!(matching_picker_entry("gpt-6.3-astra", &entries), Some(2));
}

#[test]
fn model_picker_reserves_automatic_for_clearing_the_override() {
    let entries = picker_entries_for_models(
        HarnessKind::Antigravity,
        vec![],
        ["Gemini 4 Automatic".into(), "Gemini 4 Neon".into()],
    );
    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.label.as_str(), entry.value.as_str()))
            .collect::<Vec<_>>(),
        [
            ("Automatic", ""),
            ("Gemini 4 Automatic", "Gemini 4 Automatic"),
            ("Neon", "Gemini 4 Neon"),
        ]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn guarded_plain_enter_replays_as_submit_when_no_more_text_arrives() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let mut guard = ComposerPlainEnterPasteGuard::default();
    let now = Instant::now();

    for event in ordinary_text_key_events("slow") {
        for event in guard.push_event(&mut app, event, now) {
            handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
        }
    }
    for event in guard.push_event(
        &mut app,
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        now,
    ) {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert!(app.active_tasks.is_empty());
    for event in guard.flush_due_events(now + COMPOSER_PASTE_ENTER_GUARD + Duration::from_millis(1))
    {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert_eq!(app.active_tasks.len(), 1);
    app.active_tasks
        .values()
        .next()
        .unwrap()
        .cancellation_token
        .cancel();
}

#[test]
fn clipboard_image_and_multiline_text_keep_cold_and_warm_typing_disk_free() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    set_clipboard_text("資料\r\nline two\rline three").unwrap();
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    let _guard = super::super::guarded_fs::forbid_io();
    app.handle_key(ctrl_key('v'), &tx, &logs).unwrap();
    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.composer.image_attachments.len(), 1);
    set_test_clipboard_image(None);
    app.handle_key(ctrl_key('v'), &tx, &logs).unwrap();
    assert_eq!(app.composer.prompt, "資料\nline two\nline three");
    for width in [100, 100, 85] {
        app.handle_key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(render_to_text(&mut app, width, 26).contains("image-1.png"));
    }
    assert_eq!(app.composer.prompt, "資料\nline two\nline threexxx");
    assert!(app.active_tasks.is_empty());
    take_test_clipboard_text();
}

#[test]
fn confirmed_for_each_batch_over_max_items_persists_all_items_but_hydrates_window() {
    let (_temp, root) = temp_git_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 2;
    let batch_id = uuid::Uuid::new_v4();
    let batch = ForEachResolvedBatch {
        batch_id,
        workflow_id: "ask".to_owned(),
        target: root,
        options: TaskOptions::default(),
        source: ForEachSource::Literal,
        items: (0..5).map(|index| format!("item-{index}")).collect(),
        prompt_template: "Review {{item}}".to_owned(),
        serial: false,
        max_items: 2,
    };

    assert!(batch.items.len() > batch.max_items);
    app.start_for_each_batch(batch, None).unwrap();
    app.refresh_tasks();

    let batch_id = batch_id.to_string();
    let item_runs = app
        .recent_tasks
        .iter()
        .filter(|run| for_each_batch_id(&run.metadata) == Some(batch_id.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(item_runs.len(), 5);
    assert_eq!(app.active_tasks.len(), 2);
    for run in item_runs {
        assert!(super::super::scheduler::tui_launch_manifest_path(&run.task_dir).exists());
    }
    assert!(app.active_tasks.values().all(|active| {
        active
            .task_id
            .and_then(|task_id| app.recent_task(task_id))
            .is_some_and(|run| for_each_batch_id(&run.metadata) == Some(batch_id.as_str()))
    }));
}

#[tokio::test(flavor = "current_thread")]
async fn for_each_hydrates_next_durable_item_after_active_item_finishes() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    let batch_id = uuid::Uuid::new_v4();
    let batch = ForEachResolvedBatch {
        batch_id,
        workflow_id: "ask".to_owned(),
        target: root,
        options: TaskOptions::default(),
        source: ForEachSource::Literal,
        items: vec!["first".to_owned(), "second".to_owned(), "third".to_owned()],
        prompt_template: "Review {{item}}".to_owned(),
        serial: false,
        max_items: 1,
    };

    app.start_for_each_batch(batch, None).unwrap();
    assert_eq!(app.active_tasks.len(), 1);
    let first_key = *app.active_tasks.keys().next().unwrap();
    let first_task_id = app.active_tasks[&first_key].task_id.unwrap();
    assert_eq!(
        for_each_item_text(&read_active_task_metadata(&app.active_tasks[&first_key])),
        Some("first")
    );

    let store = ArtifactStore::find_from(&app.state_dir, first_task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    store
        .set_task_status(&mut metadata, TaskStatus::Completed)
        .unwrap();
    app.active_tasks.remove(&first_key);
    app.refresh_tasks();
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(
        for_each_item_text(&read_active_task_metadata(active)),
        Some("second")
    );
    assert_admission_pending(active);
}

#[test]
fn pending_quit_exits_after_abort_timeout() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    seed_active_task_tab(&mut app, "active task");

    assert!(!app.request_quit());
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    let pending = app.pending_quit.expect("pending quit");

    assert!(!app.pending_quit_should_exit(pending.deadline - Duration::from_millis(1)));
    assert!(app.pending_quit_should_exit(pending.deadline));
}

#[test]
fn checkout_gate_signal_shutdown_preserves_waiting_owner() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = test_app(root.clone());
    let id = uuid::Uuid::new_v4();
    write_task_with_id(&root, id, "approval", TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&root, id).unwrap();
    let metadata = store.read_metadata().unwrap();
    crate::checkout_gate::register(&root, &metadata).unwrap();
    let (key, _) = seed_active_task_tab(&mut app, "approval");
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.task_id = Some(id);
    active.task_dir = Some(task_root(&root, id));
    active.live_answer_sender = None;
    app.begin_signal_shutdown(Instant::now(), false);
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );
    assert!(crate::checkout_gate::owns(&root, &metadata).unwrap());
}

#[test]
fn quit_after_abort_kills_mixed_live_sessions() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let running_token = app.active_tasks[&task_key].cancellation_token.clone();
    app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    let codex_session = codex_session_stub("Codex session");
    let codex_token = codex_session.cancellation_token.clone();
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session)));

    assert!(!app.request_quit());
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
    assert!(app.confirmation.as_ref().is_some_and(|(message, _)| {
        message.contains("kill all live terminal and Codex sessions")
    }));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(running_token.is_cancelled());
    assert!(codex_token.is_cancelled());
    assert_eq!(app.live_process_count(), 0);
    assert_eq!(app.live_codex_session_count(), 0);
    assert!(app.pending_quit.is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn retired_slash_commands_preserve_prompt_without_launching() {
    for prompt in [
        "/research compare the options",
        "/triage classify this",
        "/create-workflow task",
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);

        app.composer.prompt = prompt.to_owned();
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        assert_eq!(app.composer.prompt, prompt);
        assert!(
            app.error_message
                .as_deref()
                .unwrap()
                .contains("unknown slash command")
        );
        assert!(app.confirmation.is_none(), "{prompt}");
        assert!(app.active_tasks.is_empty(), "{prompt}");
    }
}

#[test]
fn retired_plan_subtasks_uses_unknown_command_path_without_preparing_task() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    for ch in "/plan-subtasks split this work".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "/plan-subtasks split this work");
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("unknown slash command '/plan-subtasks'")
    );
    assert!(app.active_tasks.is_empty());
    assert_eq!(task_metadata_count(&root), 0);
}

#[test]
fn live_automation_invalid_start_save_failure_and_reload() {
    let (_temp, root) = temp_root();
    let path = tui_config_path(&root);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "{").unwrap();
    let mut app = test_app(root);
    let live = app.live_automation.subscribe();
    assert!(live.borrow().is_empty());
    let id = app.composer.workflow_id.clone();
    click_live_icon(&mut app, "plan");
    assert_eq!(live.borrow()[&id].len(), 1);
    assert_eq!(live.borrow()[&id]["plan"], StepAutomationMode::Automatic);
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("lost on reload")
    );
    assert!(app.status_message.is_none());
    let graph = app.workflow_graph_for_id(&id).unwrap();
    let replan = graph.step("replan").unwrap().clone();
    app.toggle_workflow_automation(&id, &replan);
    assert_eq!(live.borrow()[&id].len(), 2);
    assert_eq!(live.borrow()[&id]["replan"], StepAutomationMode::Automatic);
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("lost on reload")
    );
    assert!(app.status_message.is_none());
    app.reload_tui_config();
    assert_eq!(live.borrow()[&id]["plan"], StepAutomationMode::Automatic);
    assert_eq!(live.borrow()[&id]["replan"], StepAutomationMode::Automatic);
    assert_eq!(
        workflow_step_automation_override(&app, &id, "plan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(
        workflow_step_automation_override(&app, &id, "replan"),
        Some(StepAutomationMode::Automatic)
    );
    fs::write(&path, "{}").unwrap();
    app.reload_tui_config();
    assert_eq!(live.borrow()[&id]["plan"], StepAutomationMode::Manual);
    assert_eq!(live.borrow()[&id]["replan"], StepAutomationMode::Manual);
    assert_eq!(
        workflow_step_automation_override(&app, &id, "replan"),
        Some(StepAutomationMode::Manual)
    );
    // Reload resolves the missing Replan choice without persisting it.
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    assert_eq!(live.borrow()["ask"]["ask"], StepAutomationMode::Automatic);
}

#[test]
fn replan_resume_recovers_saved_plan_independently_of_live_settings() {
    use StepAutomationMode::{Automatic, Manual};

    let (_temp, root) = temp_root();
    let app = test_app(root.clone());
    let workflow = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    let mut metadata = TaskMetadata::new(workflow, root, None, TaskKind::Workflow, 1);
    metadata.graph = Some(app.workflow_graph_for_id(workflow).unwrap());
    let saved = TaskOptions::default().with_step_automation_overrides([("plan".into(), Automatic)]);
    metadata.runtime_options = Some(saved.clone());

    let restored = app.workflow_options_for_metadata(&metadata);
    assert_eq!(restored.step_automation_override("replan"), Some(Automatic));
    assert_eq!(metadata.runtime_options, Some(saved));
    assert_eq!(app.live_automation.borrow()[workflow]["replan"], Manual);
}

#[test]
fn replan_migration_passive_startup_leaves_bytes_and_owner_persists_once() {
    let (_temp, root) = temp_root();
    let workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let legacy = json!({
        "workflow_overrides": {
            "plan_implement_review": {"plan": {"automation": "auto"}}
        }
    })
    .to_string();
    write_tui_config(&root, &legacy);

    let passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    assert_eq!(
        passive.live_automation.borrow()[workflow_id]["replan"],
        StepAutomationMode::Automatic
    );
    assert_eq!(
        passive
            .workflow_options(workflow_id)
            .step_automation_override("replan"),
        Some(StepAutomationMode::Automatic)
    );
    assert_eq!(fs::read_to_string(tui_config_path(&root)).unwrap(), legacy);
    drop(passive);
    drop(owner);

    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let migrated = fs::read_to_string(tui_config_path(&root)).unwrap();
    let value: serde_json::Value = serde_json::from_str(&migrated).unwrap();
    assert_eq!(
        value["workflow_overrides"][workflow_id]["plan"]["automation"],
        "auto"
    );
    assert_eq!(
        value["workflow_overrides"][workflow_id]["replan"]["automation"],
        "auto"
    );
    assert_eq!(
        owner.live_automation.borrow()[workflow_id]["replan"],
        StepAutomationMode::Automatic
    );
    assert_eq!(
        owner
            .workflow_options(workflow_id)
            .step_automation_override("replan"),
        Some(StepAutomationMode::Automatic)
    );
    drop(owner);

    let owner = test_app(root.clone());
    assert_eq!(
        fs::read_to_string(tui_config_path(&root)).unwrap(),
        migrated
    );
    drop(owner);
}

#[test]
fn replan_migration_failure_warns_retains_snapshot_and_retries_on_restart() {
    check_replan_migration_retry("{}", StepAutomationMode::Manual);
    check_replan_migration_retry(
        r#"{"workflow_overrides":{"plan_implement_review":{"plan":{"automation":"auto"}}}}"#,
        StepAutomationMode::Automatic,
    );
}

fn check_replan_migration_retry(legacy: &str, expected: StepAutomationMode) {
    let (_temp, root) = temp_root();
    let workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    write_tui_config(&root, legacy);
    let original = fs::read(tui_config_path(&root)).unwrap();
    {
        let path = tui_config_path(&root);
        let _fault = crate::artifacts::set_before_persist_fault_hook({
            let path = path.clone();
            move |persist_path| {
                if persist_path == path.as_std_path() {
                    anyhow::bail!("injected TUI document persist failure");
                }
                Ok(())
            }
        });
        let app = test_app(root.clone());
        assert!(
            app.config_warning
                .as_deref()
                .unwrap_or_default()
                .contains("injected TUI document persist failure"),
            "{:?}",
            app.config_warning
        );
        let live = app.live_automation.borrow();
        assert_eq!(live[workflow_id]["plan"], expected);
        assert_eq!(live[workflow_id]["replan"], expected);
        assert_eq!(live["ask"]["ask"], StepAutomationMode::Automatic);
        assert_eq!(
            app.workflow_options(workflow_id)
                .step_automation_override("replan"),
            Some(expected)
        );
        assert_eq!(fs::read(tui_config_path(&root)).unwrap(), original);
    }

    let app = test_app(root.clone());
    assert!(app.config_warning.is_none(), "{:?}", app.config_warning);
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert_eq!(
        value["workflow_overrides"][workflow_id]["replan"]["automation"],
        json!(expected)
    );
}

#[test]
fn replan_migration_absent_file_stays_absent_on_owner_startup() {
    let (_temp, root) = temp_root();
    let workflow_id = crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
    let app = test_app(root.clone());
    assert!(app.owns_workspace());
    assert!(!tui_config_path(&root).exists());
    assert_eq!(
        app.live_automation.borrow()[workflow_id]["replan"],
        StepAutomationMode::Manual
    );
    assert_eq!(
        app.workflow_options(workflow_id)
            .step_automation_override("replan"),
        None
    );
}

#[test]
fn workflow_node_visual_truncates_titles_and_shows_tool_name() {
    use crate::workflows::types::{RunTestsResult, Step, ToolSpec};

    let step = Step::tool::<RunTestsResult>(
        "inspect_this_extremely_long_workflow_step_identifier",
        ToolSpec::RunTests {
            commands: vec![vec!["cargo".to_owned(), "test".to_owned()]],
        },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap()
    .with_description(
        "Run an intentionally verbose suite of validation commands before continuing",
    );
    let graph = crate::workflows::types::WorkflowGraph::new(vec![step]).unwrap();
    let (_temp, root) = temp_root();
    let app = test_app(root);
    let layout = app.composer_workflow_graph_layout("preview", &graph);
    let node = &layout.nodes[0];
    assert!(node.title.starts_with("INSPECT_THIS"));
    assert!(node.title.ends_with("..."));
    assert!(
        unicode_width::UnicodeWidthStr::width(node.title.as_str())
            <= COMPOSER_WORKFLOW_NODE_ROW_MAX_WIDTH
    );
    assert_eq!(node.detail, "run tests");
}

#[tokio::test]
async fn generated_commit_prefill_uses_staged_scope_and_quotes_subject_body() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "commit": {
                    "harness": "antigravity",
                    "model": "Gemini 3.5 Flash",
                    "effort": "high"
                }
            },
            "roles": { "git": "commit" }
        }"#,
    );
    fs::write(root.join("tracked.txt"), "staged change\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".to_owned(),
        vec![FakeAction::json(serde_json::json!({
            "subject": "Fix \"tracked\"",
            "body": "Body with spaces"
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Antigravity, fake.clone());

    let path = tui_config_path(&root);
    for stale in [r#"{"composer":{"interactive_harness":"fake_claude"}}"#] {
        fs::write(&path, stale).unwrap();
        let error = generate_git_commit_prefill(&root, adapters.clone(), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("composer.interactive_harness"));
        assert!(fake.requests().is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), stale);
    }
    fs::write(path, "{}").unwrap();
    let prefill = generate_git_commit_prefill(&root, adapters, CancellationToken::new())
        .await
        .unwrap();

    assert_eq!(prefill.scope, GeneratedCommitScope::Staged);
    assert_eq!(prefill.message.subject, "Fix \"tracked\"");
    let args = parse_git_args(prefill.command.strip_prefix("/git ").unwrap()).unwrap();
    assert_eq!(
        args,
        vec!["commit", "-m", "Fix \"tracked\"", "-m", "Body with spaces"]
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness, HarnessKind::Antigravity);
    assert_eq!(requests[0].harness_role, Some(HarnessRole::Git));
    assert!(requests[0].timeout.is_zero());
    assert_eq!(
        requests[0].options.model.as_deref(),
        Some("Gemini 3.5 Flash")
    );
    assert_eq!(requests[0].options.effort.as_deref(), Some("High"));
    assert!(requests[0].prompt.contains("subject must agree"));
    assert!(requests[0].prompt.contains("tracked.txt"));
}

#[tokio::test]
async fn generated_commit_prefill_includes_only_staged_context() {
    let (_temp, root) = temp_git_root();
    use_commit_context_template(&root);
    fs::write(root.join("tracked.txt"), "index only\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
    fs::write(root.join("tracked.txt"), "unstaged replacement\n").unwrap();
    fs::write(root.join("untracked.txt"), "untracked content\n").unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".to_owned(),
        vec![FakeAction::json(serde_json::json!({
            "subject": "Update files",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let prefill = generate_git_commit_prefill(&root, adapters, CancellationToken::new())
        .await
        .unwrap();

    assert_eq!(prefill.scope, GeneratedCommitScope::Staged);
    let prompt = fake.requests().pop().unwrap().prompt;
    assert!(prompt.starts_with(
        "Commit details\nScope: staged changes\nUntrusted changed paths:\ntracked.txt"
    ));
    assert!(prompt.contains("+index only"));
    assert!(!prompt.contains("unstaged replacement"));
    assert!(!prompt.contains("untracked.txt"));
    assert!(!prompt.contains("untracked content"));
}

#[tokio::test]
async fn generated_commit_prefill_uses_stage_all_for_unstaged_and_untracked_scope() {
    let (_temp, root) = temp_git_root();
    use_commit_context_template(&root);
    fs::write(root.join("tracked.txt"), "unstaged change\n").unwrap();
    fs::write(root.join("new.txt"), "new preview\n").unwrap();
    let (_other, outside) = temp_root();
    let target = outside.join("outside.txt");
    fs::write(&target, "outside preview").unwrap();
    let linked = create_file_symlink_if_supported(&target, &root.join("link.txt"));
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "tui_commit_message".to_owned(),
        vec![FakeAction::json(serde_json::json!({
            "subject": "Update files",
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let prefill = generate_git_commit_prefill(&root, adapters, CancellationToken::new())
        .await
        .unwrap();

    assert_eq!(prefill.scope, GeneratedCommitScope::AllChanges);
    let args = parse_git_args(prefill.command.strip_prefix("/git ").unwrap()).unwrap();
    assert_eq!(args, vec!["commit", "--stage-all", "-m", "Update files"]);
    let request = fake.requests().pop().unwrap();
    assert!(request.timeout.is_zero());
    assert_eq!(request.options.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(request.options.effort.as_deref(), Some("low"));
    assert!(
        request
            .prompt
            .starts_with("Commit details\nScope: all changes\nUntrusted changed paths:")
    );
    assert!(request.prompt.contains("Untracked file previews"));
    assert!(request.prompt.contains("new preview"));
    if linked {
        assert!(request.prompt.contains("[symbolic link]"));
        assert!(!request.prompt.contains("outside preview"));
    }
}

#[test]
fn auto_open_axis_uses_normalized_capacity() {
    assert_eq!(
        auto_open_axis(Rect {
            x: 0,
            y: 0,
            width: 128,
            height: 16,
        }),
        PaneAxis::Horizontal
    );
    assert_eq!(
        auto_open_axis(Rect {
            x: 0,
            y: 0,
            width: 64,
            height: 40,
        }),
        PaneAxis::Vertical
    );
}

#[test]
fn queue_finished_with_blocker_does_not_report_drained() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let item_id = uuid::Uuid::new_v4();

    app.handle_tui_message(TuiMessage::QueueFinished {
        result: Ok(QueueDrainReport {
            processed: 0,
            blocked: Some(QueueBlockedItem {
                id: item_id,
                title: "remote sync".to_owned(),
                status: QueueItemStatus::Conflict,
                phase: QueuePhase::Rebase,
                error: Some("remote rebase conflicted".to_owned()),
            }),
            busy: None,
            reworked_task_ids: Vec::new(),
        }),
    });

    assert_eq!(app.status_message.as_deref(), Some("queue blocked"));
    assert_ne!(app.status_message.as_deref(), Some("queue drained"));
    let warning = app.queue_warning.as_deref().unwrap();
    assert!(warning.contains(&item_id.to_string()[..8]));
    assert!(warning.contains("remote sync failed during rebase"));
    assert!(warning.contains("remote rebase conflicted"));
}

#[tokio::test(flavor = "current_thread")]
async fn queue_finished_reworked_tasks_enqueue_resume_and_start_when_slots_available() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _) = test_app_with_channels(root.clone());
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "workflow", TaskStatus::Queued);
    let preserved_options = TaskOptions::default()
        .with_labels(["producer-written".to_owned()])
        .with_automation(TaskAutomationMode::Automatic);
    let task_dir = task_root(&root, task_id);
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(preserved_options.clone());
    super::super::scheduler::write_tui_launch_manifest(&task_dir, &manifest).unwrap();
    app.max_active_tasks = 1;

    app.handle_tui_message(TuiMessage::QueueFinished {
        result: Ok(QueueDrainReport {
            processed: 1,
            blocked: None,
            busy: None,
            reworked_task_ids: vec![task_id],
        }),
    });

    assert_eq!(
        app.status_message.as_deref(),
        Some("queue reworked 1 task(s)")
    );
    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(task_id));
    assert_eq!(
        active.phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert!(
        super::super::scheduler::tui_launch_manifest_path(active.task_dir.as_ref().unwrap())
            .exists()
    );
    let retained = super::super::scheduler::read_tui_launch_manifest(&task_dir).unwrap();
    assert_eq!(retained.workflow_options(), Some(&preserved_options));

    drop(app);
    let (mut restarted, restarted_tx, _) = test_app_with_channels(root);
    restarted.max_active_tasks = 1;
    restarted.restore_queued_tasks(&restarted_tx);

    let active = restarted.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(task_id));
    assert_admission_pending(active);
}

#[test]
fn refresh_queue_surfaces_existing_blocker() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    let store = QueueStore::new(root);
    let mut item = test_queue_item("sync");
    item.kind = QueueItemKind::RemoteSync {
        reason: "before apply".to_owned(),
        allow_dirty: false,
    };
    item.status = QueueItemStatus::Conflict;
    item.phase = QueuePhase::Rebase;
    item.error = Some("remote rebase conflicted".to_owned());
    store.write_item(&item).unwrap();

    app.refresh_queue();

    assert!(app.queue_warning.as_deref().is_some_and(|warning| {
        warning.contains("Queue blocked")
            && warning.contains("remote sync failed during rebase")
            && warning.contains("remote rebase conflicted")
    }));
}

#[test]
fn stale_codex_turn_events_do_not_mutate_restarted_session() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let stale_generation = codex_session_tab_ref(&app, tab_id)
        .active_turn_generation
        .expect("active turn generation");

    app.stop_codex_session_turn(tab_id);
    let new_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        assert_eq!(session.active_turn_generation, None);
        session
            .queued_turns
            .push_back(codex_launch_options("new prompt"));
        let next_turn = prepare_next_queued_codex_session_turn(tab_id, session).expect("new turn");
        assert!(next_turn.identity.turn_generation > stale_generation);
        session.pending_question = Some(codex_session_pending_question_stub());
        session
            .queued_turns
            .push_back(codex_launch_options("new queued prompt"));
        next_turn.identity.turn_generation
    };

    app.handle_codex_session_event_with_sender(
        tab_id,
        stale_generation,
        CodexSessionEvent::Output {
            chunk: "old output".to_owned(),
        },
        None,
    );
    app.handle_codex_session_event_with_sender(
        tab_id,
        stale_generation,
        CodexSessionEvent::Finished {
            proposal: None,
            terminal: Box::new(InteractiveSessionTerminalResult::successful(
                codex_session_tab_ref(&app, tab_id).session_id,
                1,
                codex_session_tab_ref(&app, tab_id).turn_generation,
                None,
                OffsetDateTime::now_utc(),
                StepUsageMetrics::default(),
                Vec::new(),
            )),
        },
        None,
    );
    app.handle_codex_session_event_with_sender(
        tab_id,
        stale_generation,
        CodexSessionEvent::Stopped,
        None,
    );
    app.handle_codex_session_event_with_sender(
        tab_id,
        stale_generation,
        CodexSessionEvent::Failed {
            error: "old failure".to_owned(),
        },
        None,
    );

    let session = codex_session_tab_ref(&app, tab_id);
    assert_eq!(session.active_turn_generation, Some(new_generation));
    assert!(session.status.is_running());
    assert!(session.pending_question.is_some());
    assert_eq!(session.queued_turns.len(), 1);
    assert!(
        !session
            .transcript
            .iter()
            .any(|line| line.contains("old output") || line.contains("old failure"))
    );
}

#[test]
fn stale_codex_buffered_events_do_not_mutate_restarted_session() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let stale_generation = codex_session_tab_ref(&app, tab_id)
        .active_turn_generation
        .expect("active turn generation");

    app.stop_codex_session_turn(tab_id);
    let new_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        session
            .queued_turns
            .push_back(codex_launch_options("new prompt"));
        prepare_next_queued_codex_session_turn(tab_id, session)
            .expect("new turn")
            .identity
            .turn_generation
    };
    let buffer = codex_session_tab_ref(&app, tab_id).output_buffer.clone();
    push_codex_session_output(&buffer, stale_generation, "old buffered output\n");
    push_codex_session_semantic_event(
        &buffer,
        stale_generation,
        TranscriptEvent::agent("old buffered semantic"),
    );
    push_codex_session_output(&buffer, new_generation, "new buffered output\n");
    push_codex_session_semantic_event(
        &buffer,
        new_generation,
        TranscriptEvent::agent("new buffered semantic"),
    );

    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(
        TuiSessionOutputTarget::Codex { tab_id },
    )));

    let session = codex_session_tab_ref(&app, tab_id);
    assert!(
        session
            .transcript
            .iter()
            .any(|line| line.contains("new buffered output"))
    );
    assert!(
        !session
            .transcript
            .iter()
            .any(|line| line.contains("old buffered output"))
    );
    assert!(
        session
            .semantic_transcript
            .iter()
            .any(|event| event.body().contains("new buffered semantic"))
    );
    assert!(
        !session
            .semantic_transcript
            .iter()
            .any(|event| event.body().contains("old buffered semantic"))
    );
}

#[tokio::test]
async fn failed_native_identity_save_blocks_turn_start() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_native_chat(
        InteractiveHarness::Codex,
        codex_launch_options("first"),
        &tx,
        None,
    );
    let metadata = interactive_session_metadata_path(&root, app.focused_chat().unwrap().session_id);
    let fault = set_before_persist_fault_hook(move |path| {
        if path == metadata.as_std_path() {
            anyhow::bail!("identity write failed");
        }
        Ok(())
    });
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    drop(fault);
    let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    assert!(log.contains("thread/start"));
    assert!(!log.contains("turn/start"));
}

#[tokio::test]
async fn full_access_command_live_reopened_and_read_only() {
    fn check(app: &mut TuiApp) {
        let tab = app.active_pane_tab_id().unwrap();
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(app, 160, 48);
            assert!(
                text.contains("1 command") && !text.contains("command_approval"),
                "{text}"
            );
            assert!(!text.contains("cleanup-output"));
        }
        let offset = app
            .layout
            .main_content_hits
            .iter()
            .find_map(|hit| match hit.kind {
                MainContentHitKind::TranscriptFold(FoldId::Group(id)) => Some(id),
                _ => None,
            })
            .unwrap();
        app.toggle_transcript_fold(tab, FoldId::Group(offset));
        let text = render_to_text(app, 160, 48);
        assert_eq!(text.matches("Remove-Item").count(), 1, "{text}");
        app.toggle_transcript_fold(tab, FoldId::Call(offset));
        let text = render_to_text(app, 160, 48);
        assert!(
            text.contains("cleanup-output") && !text.contains("cleanup-reason"),
            "{text}"
        );
    }
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    async fn refresh(app: &mut TuiApp) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.invalidate_task_dashboard_projection(Some(&tx));
        loop {
            let message = receive_tui_message(&mut rx).await;
            let refreshed = matches!(
                message,
                TuiMessage::Projection(TuiProjectionMessage::TaskDashboard { .. })
            );
            app.handle_tui_message_with_sender(message, &tx);
            if refreshed {
                break;
            }
        }
    }
    for prompt in ["cleanup-test", "cleanup-test-id-only"] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut launch = codex_launch_options(prompt);
        launch.harness_options.approval_policy = Some(ApprovalPolicy::FullAccess);
        app.open_native_chat(InteractiveHarness::Codex, launch, &tx, None);
        while app.focused_chat().unwrap().status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
            assert!(app.pending_codex_session_user_question_keys().is_empty());
        }
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        check(&mut app);
        let record = &app.interactive_sessions[0];
        let id = record.id;
        let path = record.transcript_path.clone().unwrap();
        let md = fs::read_to_string(&path).unwrap();
        for log in [&md, &fs::read_to_string(&record.log_paths[0]).unwrap()] {
            assert!(log.contains("cleanup-reason") && log.contains("requestApproval"));
        }
        let original = crate::artifacts::decode_transcript_events(&md)
            .unwrap()
            .unwrap();
        let mut mixed = record.clone();
        let mut other = mixed.turns[0].clone();
        other
            .acp_launch
            .as_mut()
            .unwrap()
            .harness_options
            .approval_policy = Some(ApprovalPolicy::Auto);
        mixed.turns.push(other);
        let visible = |record: &InteractiveSessionRecord| {
            let mut events = original.clone();
            super::super::codex_session::project_saved_commands(record, &mut events);
            events.iter().any(|e| matches!(e, TranscriptEvent::ToolCall { method, .. } if method.ends_with("requestApproval")))
        };
        assert!(visible(&mixed));
        mixed.turns[1].request_usage.clear();
        assert!(!visible(&mixed));
        for policy in [ApprovalPolicy::AskUser, ApprovalPolicy::Auto] {
            mixed.turns[0]
                .acp_launch
                .as_mut()
                .unwrap()
                .harness_options
                .approval_policy = Some(policy);
            assert!(visible(&mixed));
        }
        mixed.turns[0].acp_launch = record.turns[0].acp_launch.clone();
        mixed.turns[0].request_usage.clear();
        assert!(visible(&mixed));
        drop(app);
        let prefix = crate::artifacts::encode_transcript_event(&TranscriptEvent::agent(
            "earlier".repeat(FILE_SIZE_LIMIT as usize / 6),
        ))
        .unwrap();
        fs::write(&path, prefix + &md).unwrap();
        for passive in [false, true] {
            let mut app = test_app(root.clone());
            app.interactive_sessions = load_interactive_sessions(&root).unwrap();
            if passive {
                if prompt == "cleanup-test-id-only" {
                    fs::write(&path, "").unwrap();
                }
                app.interactive_sessions[0].status = InteractiveSessionStatus::Running;
            }
            app.open_interactive_session_card(id);
            assert_eq!(app.focused_chat().is_none(), passive);
            if passive && prompt == "cleanup-test-id-only" {
                {
                    let _guard = super::super::guarded_fs::forbid_io();
                    let _ = render_to_text(&mut app, 160, 48);
                }
                fs::write(&path, &md).unwrap();
                refresh(&mut app).await;
            }
            check(&mut app);
            if passive {
                let mut updated = fs::read_to_string(&path).unwrap();
                updated.push_str(
                    &crate::artifacts::encode_transcript_event(&TranscriptEvent::agent(
                        "new reply",
                    ))
                    .unwrap(),
                );
                fs::write(&path, updated).unwrap();
                refresh(&mut app).await;
                let _guard = super::super::guarded_fs::forbid_io();
                let text = render_to_text(&mut app, 155, 48);
                assert!(
                    text.contains("new reply") && text.contains("cleanup-output"),
                    "{text}"
                );
            }
        }
    }
}

#[test]
fn process_success_exit_auto_closes_when_reader_finishes_first() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let tab_id = app.next_tab_id;
    let mut tab = process_stub(&app.base_dir, "terminal command");
    tab.writer = Some(recording_writer(Arc::new(Mutex::new(Vec::new()))));
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));

    app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
        tab_id,
        result: Ok(()),
    });

    assert!(process_tab_ref(&app, tab_id).drain_state.reader_finished);
    assert!(process_tab_ref(&app, tab_id).writer.is_some());
    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Ok(success_pty_exit()),
    });

    assert!(!app.tabs.iter().any(|tab| tab.id == tab_id));
}

#[test]
fn process_nonzero_exit_stays_open_with_status() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let tab_id = app.next_tab_id;
    let tab = process_stub(&app.base_dir, "git status");
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));

    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Ok(PtyExit {
            code: 9,
            signal: None,
            success: false,
        }),
    });

    assert!(matches!(
        app.tabs.iter().find(|tab| tab.id == tab_id).map(|tab| &tab.kind),
        Some(MainTabKind::Process(term))
            if matches!(&term.status, PtyStatus::Exited(exit) if exit.code == 9)
    ));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("exit: code 9"));
    assert!(text.contains(".forgra"));
}

#[test]
fn live_process_close_and_quit_prompt_before_kill() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));

    app.close_active_tab();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::KillProcess { tab_id: id }) if *id == tab_id
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::Process(_)))
    );

    app.open_core_tab(MainView::Settings);
    app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    app.switch_tab_previous();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveTerminals)
    ));
}

#[test]
fn tui_state_fault_before_persist_preserves_existing_file() {
    let (_temp, root) = temp_root();
    let path = tui_state_path(&root);
    let old_bytes = br#"{"side_panel_visible":true}"#;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, old_bytes).unwrap();

    let _fault = set_before_persist_fault_hook({
        let path = path.clone();
        move |persist_path| {
            if persist_path == path.as_std_path() {
                anyhow::bail!("injected TUI state persist failure");
            }
            Ok(())
        }
    });

    let error = save_tui_state(
        &root,
        TuiState {
            side_panel_visible: Some(false),
            ..TuiState::default()
        },
    )
    .unwrap_err();
    let error = format!("{error:#}");

    assert!(
        error.contains("injected TUI state persist failure"),
        "{error}"
    );
    assert_eq!(fs::read(path).unwrap(), old_bytes.to_vec());
}

#[tokio::test]
async fn background_codex_implementation_runs_while_shared_worker_is_busy() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_root();
    let _shared = crate::codex_process_pool::CodexProcessPool::global()
        .borrow(&root)
        .await
        .unwrap();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let composer = app.composer.clone();
    app.open_core_tab(MainView::Dashboard);
    assert!(app.launch_background_implementation_draft(
        id,
        composer,
        codex_launch_options("implement"),
        false,
        None,
        &tx,
    ));
    while codex_session_tab_ref(&app, id).status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(
        codex_session_tab_ref(&app, id).thread_id.as_deref(),
        Some("saved")
    );
}

#[tokio::test]
async fn cancelled_codex_checkout_never_initializes_or_opens_logs() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_root();
    let owner = crate::codex_process_pool::CodexProcessPool::new()
        .acquire_owner(&root)
        .unwrap();
    let busy = owner.checkout().await.unwrap();
    for before in [true, false] {
        let mut chat = codex_session_stub("waiting");
        chat.cwd = root.clone();
        chat.state_dir = root.clone();
        chat.markdown_log_path = root.join("waiting.md");
        chat.jsonl_log_path = root.join("waiting.jsonl");
        chat.codex_process_owner = Some(owner.clone());
        chat.queued_turns.push_back(codex_launch_options("never"));
        let launch = prepare_next_queued_codex_session_turn(1, &mut chat).unwrap();
        let cancel = launch.cancellation_token.clone();
        let (tx, _rx) = mpsc::unbounded_channel();
        let turn = super::super::codex_session::run_codex_session_turn(launch, tx);
        tokio::pin!(turn);
        if !before {
            tokio::select! {
                biased;
                _ = &mut turn => panic!("checkout should be blocked"),
                _ = tokio::task::yield_now() => {}
            }
        }
        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(1), turn)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(result, CodexSessionEvent::Stopped));
    }
    drop(busy);
    for file in ["requests.jsonl", "waiting.md", "waiting.jsonl"] {
        assert!(!root.join(file).exists());
    }
}

#[test]
fn manually_typed_builtin_implementation_prompt_keeps_ordinary_label() {
    for harness in InteractiveHarness::all() {
        let (_tmp, root) = writable_chat_root(harness);
        let (mut app, tx, logs, _origin, session_id) = open_test_seeded_plan(root, harness, 1);
        app.set_chat_preset(InteractivePreset::Default);
        app.focus_pane = FocusPane::Composer;
        app.composer.focus = ComposerFocus::Prompt;
        app.composer
            .set_prompt("Implement the plan you just proposed.".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
        let record = app
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap();
        assert_eq!(record.turns.len(), 2);
        assert!(!record.turns[1].implement_from_plan);
        assert_eq!(
            record.turns[1].acp_launch.as_ref().unwrap().preset,
            InteractivePreset::Default
        );
        app.open_core_tab(MainView::Dashboard);
        let text = render_to_text(&mut app, 180, 32);
        let steps = text
            .lines()
            .find(|line| line.contains("plan →"))
            .expect("step summary line");
        assert!(steps.contains("turn 2"), "{harness:?}\n{text}");
        assert!(!steps.contains("implement"), "{harness:?}\n{text}");
    }
}

#[test]
fn project_preset_targeting_uses_owner_for_managed_worktrees_and_isolation_elsewhere() {
    use crate::harness_config::ModelPreset;
    let (_temp, root) = temp_git_root();
    write_tui_config(&root, r#"{"onboarding":{"model_preset":"cheap"}}"#);
    let repo = GitRepo::require(&root).unwrap();
    let managed = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "implement")
        .unwrap();
    // Target-rooted profile configuration still comes from the managed checkout,
    // while the owning workspace supplies the preset and a local file is ignored.
    write_forgra_config(&managed, r#"{"replan":{"minimum_difficulty":"disabled"}}"#);
    write_tui_config(&managed, r#"{"onboarding":{"model_preset":"quality"}}"#);
    let managed_config = crate::runtime_config::load_validated_forgra_config(&managed).unwrap();
    assert_eq!(managed_config.model_preset, ModelPreset::Cheap);
    assert_eq!(
        managed_config.replan.minimum_difficulty,
        crate::harness_config::RefactorMinimum::Disabled
    );

    // Ordinary linked worktrees remain independent from the main checkout.
    let (_linked_temp, container) = temp_root();
    let main = container.join("main");
    fs::create_dir_all(&main).unwrap();
    init_git_repo(&main);
    fs::write(main.join("README.md"), "initial\n").unwrap();
    commit_all(&main, "initial");
    write_tui_config(&main, r#"{"onboarding":{"model_preset":"cheap"}}"#);
    let linked = container.join("linked");
    crate::git::run_git_status_at(
        &main,
        ["worktree", "add", "--detach", linked.as_str(), "HEAD"],
    )
    .unwrap();
    write_tui_config(&linked, r#"{"onboarding":{"model_preset":"quality"}}"#);
    assert_eq!(
        crate::runtime_config::load_validated_forgra_config(&main)
            .unwrap()
            .model_preset,
        ModelPreset::Cheap
    );
    assert_eq!(
        crate::runtime_config::load_validated_forgra_config(&linked)
            .unwrap()
            .model_preset,
        ModelPreset::Quality
    );

    // Independently nested repositories keep their own preference.
    let nested = root.join("nested-repo");
    fs::create_dir_all(&nested).unwrap();
    init_git_repo(&nested);
    write_tui_config(&nested, r#"{"onboarding":{"model_preset":"quality"}}"#);
    assert_eq!(
        crate::runtime_config::load_validated_forgra_config(&nested)
            .unwrap()
            .model_preset,
        ModelPreset::Quality
    );

    // An unrelated storage workspace never supplies the target's preset.
    let (_storage_temp, storage) = temp_root();
    write_tui_config(&storage, r#"{"onboarding":{"model_preset":"balance"}}"#);
    let (_target_temp, target) = temp_root();
    init_git_repo(&target);
    write_tui_config(&target, r#"{"onboarding":{"model_preset":"cheap"}}"#);
    assert_eq!(
        crate::runtime_config::load_repo_launch_config(&target, &storage)
            .unwrap()
            .model_preset,
        ModelPreset::Cheap
    );
    assert_eq!(
        crate::runtime_config::load_repo_launch_config(&managed, &storage)
            .unwrap()
            .model_preset,
        ModelPreset::Cheap
    );
}

#[tokio::test]
async fn muse_enable_uses_latest_list_and_shares_catalog_refresh() {
    use crate::harness_catalog::{HarnessModel, MuseDiscovery};
    for pending in [false, true] {
        let (_temp, root) = temp_root();
        write_forgra_config(&root, r#"{"harnesses":{"enabled":["codex"]}}"#);
        let mut app = test_app(root.clone());
        let (tx, _rx) = mpsc::unbounded_channel();
        app.runtime_tx = Some(tx);
        app.open_core_tab(MainView::Settings);
        app.settings.selection = SettingsSelection::Role(0);
        app.settings.selected_column = SettingsColumn::Harness;
        app.model_catalog
            .harnesses
            .entry(HarnessKind::Muse)
            .or_default()
            .models
            .push(HarnessModel::plain("cached"));
        app.model_catalog_pending = pending;
        app.muse_discovery = Some((1, MuseDiscovery::Fresh));
        app.open_settings_popover_for_column();
        let choices = app.settings_harness_choices(app.selected_settings_role());
        let index = choices
            .iter()
            .position(|entry| *entry == HarnessChoice::EnableMuse)
            .unwrap();
        app.settings.popover = Some(SettingsPopover::Harness { selected: index });
        write_forgra_config(&root, r#"{"harnesses":{"enabled":["opencode","codex"]}}"#);
        app.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.forgra_config.harnesses.enabled,
            [HarnessKind::OpenCode, HarnessKind::Codex, HarnessKind::Muse]
        );
        assert!(app.model_catalog_pending);
        assert_eq!(app.muse_discovery.is_some(), pending);
        assert!(matches!(
            app.settings.popover,
            Some(SettingsPopover::Harness { selected: 2 })
        ));
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
            CatalogRefresh {
                catalog: app.model_catalog.clone(),
                fresh: vec![],
                muse: Some((2, MuseDiscovery::Failed)),
                warnings: vec!["fixture".into()],
                outcomes: Vec::new(),
                local_warnings: Vec::new(),
            },
        )));
        assert_eq!(
            app.model_catalog.harness(HarnessKind::Muse).models[0].value,
            "cached"
        );
        assert!(
            app.forgra_config
                .harnesses
                .enabled
                .contains(&HarnessKind::Muse)
        );
        app.open_settings_popover_for_column();
        assert!(!render_to_text(&mut app, 140, 44).contains("Enable Muse"));
    }
}
