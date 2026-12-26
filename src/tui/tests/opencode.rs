use super::*;
use uuid::Uuid;

fn ask_override_app(root: &Utf8Path) -> TuiApp {
    write_forgra_config(
        root,
        r#"{"roles":{"ask":"primary"},"harness_profiles":{"primary":{"harness":"codex","approval_policy":"full_access"}}}"#,
    );
    let mut app = test_app(root.to_owned());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".into();
    assert!(app.update_workflow_node_override("ask", "ask", |step| step.select_opencode(None)));
    app
}

#[test]
fn opencode_ask_fix_skips_consent_and_reuses_pending() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let mut app = ask_override_app(&root);
    let (tx, logs) = test_channels();
    let (id, _) = write_step_error_task(
        &root,
        "test",
        TaskStatus::Failed,
        &[("implement", Some("failed"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(id);
    show_dashboard_for_modal(&mut app);
    app.reveal_pending_modal_dialogs();
    render_to_text(&mut app, 140, 32);
    let origin = app.popup_fix().unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT),
        &tx,
        &logs,
    )?;
    assert!(app.pending_step_failure_dialog().is_none());
    let ask = origin.pending(&root)?.unwrap();
    let saved = ArtifactStore::open(&root, ask)?
        .read_metadata()?
        .runtime_options
        .unwrap();
    assert!(saved.uses_explain());
    assert!(saved.harness_override_for_step("ask").is_none());
    assert_eq!(
        saved.automation(),
        crate::workflows::types::TaskAutomationMode::Automatic
    );
    assert!(saved.profile_approvals.is_empty());
    assert!(app.launch_fix(Some(origin), &tx));
    assert!(app.opencode_view.is_none());
    assert!(app.status_message.unwrap().contains(&ask.to_string()));
    Ok(())
}

#[test]
fn opencode_ask_images_wait_for_consent_including_serial() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let mut app = ask_override_app(&root);
    let (tx, logs) = test_channels();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    app.handle_key(ctrl_key('v'), &tx, &logs)?;
    set_test_clipboard_image(None);
    let staging = forgra_root(&root).join("tmp/composer-attachments");
    for prompt in ["Review", "/serial Review"] {
        app.composer.set_prompt(prompt.into());
        app.handle_key(enter, &tx, &logs)?;
        assert!(render_to_text(&mut app, 140, 32).contains("›  Cancel"));
        app.handle_key(enter, &tx, &logs)?;
        assert_eq!(app.composer.image_attachments.len(), 1);
        assert!(!staging.exists());
    }
    app.handle_key(enter, &tx, &logs)?;
    render_to_text(&mut app, 140, 32);
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    let task = read_active_task_metadata(app.active_tasks.values().next().unwrap());
    assert_eq!(task.input.unwrap().image_attachments.len(), 1);
    Ok(())
}

#[test]
fn opencode_ask_delayed_batch_survives_cancel() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let mut app = ask_override_app(&root);
    let (tx, logs) = test_channels();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let scope = crate::opencode_trust::ask::Scope::load(&root)?;
    scope.set(true)?;
    app.submit_for_each_command(
        "--max-items 1 --items [alpha,beta] --do 'Review {{item}}'",
        &tx,
    )?;
    scope.set(false)?;
    show_dashboard_for_modal(&mut app);
    app.reveal_pending_modal_dialogs();
    for cancel in [KeyCode::Esc, KeyCode::Enter] {
        render_to_text(&mut app, 140, 32);
        app.handle_key(enter, &tx, &logs)?;
        assert!(render_to_text(&mut app, 140, 32).contains("›  Cancel"));
        app.handle_key(KeyEvent::new(cancel, KeyModifiers::NONE), &tx, &logs)?;
        let Some((_, ConfirmAction::RunForEachBatch { batch })) = &app.confirmation else {
            panic!("missing resolved batch");
        };
        assert_eq!(batch.items, ["alpha", "beta"]);
        assert!(app.active_tasks.is_empty());
    }
    scope.set(true)?;
    app.handle_key(enter, &tx, &logs)?;
    assert_eq!(app.active_tasks.len(), 2);
    Ok(())
}

#[test]
fn opencode_ask_audit_checks_first_use_and_inherited_child_approval() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let mut app = ask_override_app(&root);
    let (tx, logs) = test_channels();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let command = "/audit-codebase --yes queue";
    app.composer.set_prompt(command.into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(render_to_text(&mut app, 140, 32).contains("›  Cancel"));
    app.handle_key(enter, &tx, &logs)?;
    assert_eq!(app.composer.prompt, command);
    assert!(app.active_tasks.is_empty());
    app.handle_key(enter, &tx, &logs)?;
    render_to_text(&mut app, 140, 32);
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    let request = app.pending_audit_codebase_extractors.pop_first().unwrap().1;
    let (id, _) = write_completed_audit_codebase_modules_task(
        &root,
        "queue",
        json!({"modules":[audit_module_json("Queue", ["src/queue.rs"])]}),
    );
    app.pending_audit_codebase_extractors.insert(id, request);
    crate::opencode_trust::ask::revoke_existing(&root)?;
    app.handle_audit_codebase_modules_terminal_run(id, TaskStatus::Completed, None)?;
    assert!(render_to_text(&mut app, 140, 32).contains("›  Cancel"));
    assert_eq!(app.active_tasks.len(), 1);
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    let children: Vec<_> = app
        .active_tasks
        .values()
        .filter(|task| task.workflow_id == "ask")
        .map(read_active_task_metadata)
        .collect();
    assert!(children.len() > 1, "{:?}", app.error_message);
    for child in children {
        assert!(!child.is_user_ask());
        assert!(crate::opencode_trust::ask::saved_full_access(
            &child.runtime_options.unwrap()
        ));
    }
    Ok(())
}

#[test]
fn opencode_ask_scoped_settings_and_inherited_provider_revocation() -> anyhow::Result<()> {
    use crate::opencode_trust::ask::Scope;
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"ask":"shared","plan":"shared"},"harness_profiles":{"shared":{"harness":"opencode","approval_policy":"full_access"}}}"#,
    );
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    let ignored = |app: &mut TuiApp| {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(app, 150, 48)
            .matches("Full Access (ignored)")
            .count()
    };
    assert_eq!(ignored(&mut app), 2);
    let scope = Scope::load(&root)?;
    app.confirm_ask_trust(scope.clone(), crate::tui::opencode::AskAction::Manage);
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert!(render_to_text(&mut app, 150, 32).contains("actual checkout"));
    app.handle_key(down, &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(scope.trusted(true)?);
    assert!(!crate::opencode_trust::repo_is_trusted(&root));
    assert_eq!(ignored(&mut app), 1);
    app.refresh_project_state();
    assert_eq!(ignored(&mut app), 1);
    assert!(app.update_workflow_node_override("ask", "ask", |step| {
        step.model = Some("opencode/fixture-model".into());
        step.effort = Some("high".into());
    }));
    assert!(scope.trusted(true)?);
    assert!(app.update_workflow_node_override("ask", "ask", |step| {
        step.harness = Some(HarnessKind::Codex);
    }));
    assert!(!scope.trusted(true)?);
    assert_eq!(ignored(&mut app), 2);
    assert!(app.update_workflow_node_override("ask", "ask", |step| {
        step.select_opencode(None);
    }));
    assert!(!scope.trusted(false)?);
    Ok(())
}

#[test]
fn opencode_ask_batch_and_backlog_confirm_before_queueing() -> anyhow::Result<()> {
    use crate::opencode_trust::ask::Scope;
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"ask":"primary"},"harness_profiles":{"primary":{"harness":"codex","approval_policy":"full_access"}}}"#,
    );
    let item = add_backlog_item(&root, "Pending".into(), "ask".into(), vec![], &[])?;
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".into();
    assert!(app.update_workflow_node_override("ask", "ask", |step| step.select_opencode(None)));
    let scope = Scope::load(&root)?;
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    let command = "/for-each --items [alpha,beta] --do 'Review {{item}}'";
    app.composer.set_prompt(command.into());
    render_to_text(&mut app, 140, 32);
    app.handle_key(enter, &tx, &logs)?;
    assert!(render_to_text(&mut app, 140, 32).contains("›  Cancel"));
    app.handle_key(enter, &tx, &logs)?;
    assert_eq!(app.composer.prompt, command);
    assert!(app.active_tasks.is_empty());
    assert_eq!(task_metadata_count(&root), 1);
    app.handle_key(enter, &tx, &logs)?;
    assert!(render_to_text(&mut app, 140, 32).contains("actual checkout"));
    app.handle_key(down, &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(scope.trusted(true)?);
    assert!(app.opencode_view.is_none());
    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.active_tasks.len(), 2);

    scope.set(false)?;
    app.queue_selected_backlog_item(&tx);
    assert!(render_to_text(&mut app, 140, 32).contains("›  Cancel"));
    app.handle_key(enter, &tx, &logs)?;
    assert_eq!(load_backlog_items(&root)?[0].id, item.id);
    assert_eq!(app.active_tasks.len(), 2);
    app.queue_selected_backlog_item(&tx);
    assert!(render_to_text(&mut app, 140, 32).contains("actual checkout"));
    app.handle_key(down, &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(scope.trusted(true)?);
    assert!(load_backlog_items(&root)?.is_empty());
    assert_eq!(app.active_tasks.len(), 3);
    Ok(())
}

#[tokio::test]
async fn opencode_ask_full_access_why_override_and_retry() -> anyhow::Result<()> {
    use crate::opencode_trust::ask::Scope;
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"ask":"primary"},"harness_profiles":{"primary":{"harness":"codex","approval_policy":"full_access"}},"remembered_opencode":{"ask":{"model":"opencode-go/deepseek-v4.1-flash","effort":"max"}}}"#,
    );
    let mut source = TaskMetadata::new("failed", root.clone(), None, TaskKind::Workflow, 1);
    source.status = TaskStatus::Failed;
    ArtifactStore::create(&root, &source)?;
    let mut options = TaskOptions::with_step_harness_overrides([(
        "ask".into(),
        StepHarnessOverride {
            harness: Some(HarnessKind::OpenCode),
            follow_opencode_role: true,
            ..Default::default()
        },
    )]);
    options.diagnostic = crate::diagnostic::Origin::workflow(&source);
    assert!(options.diagnostic.is_some());
    assert!(Scope::for_launch(&root, &options)?.is_none());
    assert!(!crate::opencode_trust::repo_is_trusted(&root));
    let runner = TaskRunner::new(
        crate::workflows::built_in_registry()?,
        HarnessAdapterMap::real(),
    );
    let result = runner
        .start_controlled_with_options(
            "ask",
            WorkflowInput {
                target: root.clone(),
                user_prompt: "Why?".into(),
                input: None,
                image_attachments: vec![],
            },
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    let store = ArtifactStore::open(&root, result.task_id)?;
    assert_eq!(
        result.status,
        TaskStatus::Completed,
        "{:?}",
        store.read_metadata()?.steps
    );
    let saved = store.read_metadata()?.runtime_options.unwrap();
    assert_eq!(
        saved.profile_approvals[&HarnessRole::WorkflowAsk],
        Some(ApprovalPolicy::FullAccess)
    );
    assert!(!store.question_path("ask").exists());
    let audit = store.read_harness_invocations("ask")?.pop().unwrap();
    assert_ne!(audit.cwd, root);
    assert_eq!(
        audit.requested_model.as_deref(),
        Some("opencode-go/deepseek-v4.1-flash")
    );
    assert_eq!(audit.requested_effort.as_deref(), Some("max"));
    assert_eq!(audit.requested_approval.as_deref(), Some("auto"));
    let approval = audit.actual.unwrap().approval.unwrap();
    assert_eq!(approval.effective, ApprovalPolicy::Auto);
    assert_eq!(approval.provider_setting, "forgra-readonly");
    let transcript = fs::read_to_string(store.step_transcript_path("ask"))?;
    assert!(!transcript.contains("OpenCode Full Access"));
    let mut app = test_app(root.clone());
    app.continue_ask(result.task_id);
    let key = app.focused_ask().unwrap();
    assert!(key.full_access_scope(&root)?.is_none());
    let tab = app.focused_chat().unwrap();
    assert_eq!(tab.ask_role, HarnessRole::Explain);
    assert_eq!(tab.harness, InteractiveHarness::OpenCode);
    let mut elevated = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        opencode_agent: Some("custom".into()),
        ..Default::default()
    };
    key.apply_approval(&root, tab.harness, &mut elevated)?;
    assert!(!elevated.full_access_requested());
    assert!(elevated.opencode_agent.is_none());

    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.composer.set_prompt("First follow-up".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    while app.focused_chat().unwrap().pending_first_send.is_some() {
        let message = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(message, &tx);
    }
    let mut queued = codex_launch_options("Queued follow-up");
    queued.harness_options.approval_policy = Some(ApprovalPolicy::FullAccess);
    app.submit_focused_codex_session_turn(queued, &tx);
    assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    let record = key.load(&root)?.unwrap();
    assert_eq!(record.turns.len(), 2);
    assert!(
        record
            .turns
            .iter()
            .all(|turn| turn
                .approval
                .as_ref()
                .is_some_and(|a| a.effective == ApprovalPolicy::Auto
                    && a.provider_setting == "forgra-readonly"))
    );
    drop(app);
    assert_eq!(
        runner
            .retry_step(&root, result.task_id, "ask")
            .await?
            .status,
        TaskStatus::Completed
    );
    Ok(())
}

#[tokio::test]
async fn opencode_ask_full_access_pauses_until_trusted_on_resume() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"ask":"code"},"harness_profiles":{"code":{"harness":"opencode","model":"opencode/fixture-model","approval_policy":"full_access"}}}"#,
    );
    let runner = TaskRunner::new(
        crate::workflows::built_in_registry()?,
        HarnessAdapterMap::real(),
    );
    let input = WorkflowInput {
        target: root.clone(),
        user_prompt: "ASK_SHELL_73".into(),
        input: None,
        image_attachments: vec![],
    };
    let result = runner.start("ask", input.clone(), 1).await?;
    assert_eq!(result.status, TaskStatus::Stopped);
    let store = ArtifactStore::open(&root, result.task_id)?;
    let metadata = store.read_metadata()?;
    assert!(format!("{:?}", metadata.steps).contains("Ask step menu"));
    assert!(metadata.step_executions.is_empty());
    crate::opencode_trust::ask::Scope::load(&root)?.set(true)?;
    let resumed = runner.resume(&root, result.task_id).await?;
    assert_eq!(
        resumed.status,
        TaskStatus::Completed,
        "{:?}",
        store.read_metadata()?.steps
    );
    assert!(!store.question_path("ask").exists());
    let mut question = input.clone();
    question.user_prompt = "ASK_PLAN_QUESTION".into();
    let waiting = runner.start("ask", question, 1).await?;
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let mut mutation = input;
    mutation.user_prompt = "ASK_SIMULATE_MUTATION".into();
    let stopped = runner.start("ask", mutation, 1).await?;
    assert_eq!(stopped.status, TaskStatus::Stopped);
    let violation = ArtifactStore::open(&root, stopped.task_id)?;
    assert!(
        violation
            .read_logs("ask")?
            .1
            .contains("read-only mutation policy violation")
    );
    assert!(!root.join("unexpected-change.txt").exists());
    Ok(())
}

#[tokio::test]
async fn opencode_ask_full_access_continue_plan_cancel_restart_and_revoke() -> anyhow::Result<()> {
    use crate::opencode_trust::ask::Scope;
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Saved answer");
    let store = ArtifactStore::open(&root, id)?;
    let mut metadata = store.read_metadata()?;
    metadata.steps[0].harness = Some(HarnessKind::OpenCode);
    let mut options = TaskOptions::default();
    options
        .profile_approvals
        .insert(HarnessRole::WorkflowAsk, Some(ApprovalPolicy::FullAccess));
    metadata.runtime_options = Some(options);
    store.replace_metadata(&metadata)?;
    let before = fs::read(store.metadata_path())?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.continue_ask(id);
    app.set_chat_preset(InteractivePreset::Plan);
    app.composer.set_prompt("ASK_SHELL_73".into());
    app.handle_key(enter, &tx, &logs)?;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [84, 120, 120] {
            let text = render_to_text(&mut app, width, 32);
            assert!(
                text.contains("›  Cancel") && text.contains("actual checkout"),
                "{text}"
            );
        }
    }
    app.handle_key(enter, &tx, &logs)?;
    assert_eq!(app.composer.prompt, "ASK_SHELL_73");
    let scope = Scope::load(&root)?;
    assert!(!scope.trusted(true)?);
    app.handle_key(enter, &tx, &logs)?;
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    assert!(render_to_text(&mut app, 120, 32).contains("actual checkout"));
    app.handle_key(down, &tx, &logs)?;
    super::super::runtime::handle_terminal_event(&mut app, &tx, &logs, Event::Resize(120, 10))?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(!scope.trusted(true)?);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 10);
            assert!(text.contains("Resize to confirm"), "{text}");
            assert!(!text.contains("Trust Full Access"));
        }
    }
    app.handle_key(down, &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(!scope.trusted(true)?);
    assert_eq!(app.composer.prompt, "ASK_SHELL_73");
    assert!(render_to_text(&mut app, 120, 32).contains("actual checkout"));
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    while app.focused_chat().unwrap().pending_first_send.is_some() {
        let message = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(message, &tx);
    }
    let prompt = "ASK_SHELL_73";
    let approval = "OpenCode Full Access · forgra-readonly";
    let text = opencode_prompt_frame(&mut app, prompt, 0);
    assert!(text.find(prompt) < text.find(approval), "{text}");
    assert!(app.focused_chat().unwrap().turn_body_bytes > 0);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    let text = opencode_prompt_frame(&mut app, prompt, 0);
    let context = text.find("Using saved Ask context").unwrap();
    assert!(text.find(prompt).unwrap() < context, "{text}");
    assert!(context < text.find(approval).unwrap(), "{text}");
    assert!(scope.trusted(true)?);
    assert!(!crate::opencode_trust::repo_is_trusted(&root));
    let key = app.focused_ask().unwrap();
    let record = key.load(&root)?.unwrap();
    let turn = record.turns.last().unwrap();
    assert_eq!(
        turn.approval.as_ref().unwrap().effective,
        ApprovalPolicy::FullAccess
    );
    assert_eq!(
        record.ask.unwrap().launches[&turn.index].preset,
        InteractivePreset::Plan
    );
    assert_eq!(fs::read(store.metadata_path())?, before);
    drop(app);
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    app.composer.set_prompt("again".into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.opencode_view.is_none());
    while app.focused_chat().unwrap().pending_first_send.is_some() {
        let message = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(message, &tx);
    }
    let queued = codex_launch_options("ASK_SHELL_73 queued");
    app.submit_focused_codex_session_turn(queued, &tx);
    assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    let history = key.load(&root)?.unwrap();
    assert_eq!(history.turns.len(), 3);
    assert!(history.turns.iter().all(|turn| {
        turn.approval
            .as_ref()
            .is_some_and(|a| a.effective == ApprovalPolicy::FullAccess)
    }));
    app.composer.set_prompt("last trusted reply".into());
    app.handle_key(enter, &tx, &logs)?;
    while app.focused_chat().unwrap().pending_first_send.is_some() {
        let message = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(message, &tx);
    }
    app.composer.set_prompt("hold this reply".into());
    app.submit_focused_codex_session_turn(codex_launch_options("hold this reply"), &tx);
    assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);
    app.composer.clear_prompt();
    scope.set(false)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|s| s.contains("Ask step menu")),
        "{:?}",
        app.error_message
    );
    assert_eq!(app.composer.prompt, "hold this reply");
    app.composer.set_prompt("revoked".into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.opencode_view.is_some());
    assert_eq!(app.composer.prompt, "revoked");
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)?;
    let path = crate::opencode_trust::trust_path_for_repo(&root)?
        .with_file_name("forgra-opencode-ask-trust.json");
    let future = r#"{"version":2,"fingerprint":"future","granted":true}"#;
    fs::write(&path, future)?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.opencode_view.is_none());
    let error = app.error_message.unwrap();
    assert!(error.contains("Unsupported OpenCode Ask"));
    assert!(error.contains("Trust Full Access in the Ask step menu"));
    assert_eq!(app.composer.prompt, "revoked");
    assert_eq!(fs::read_to_string(path)?, future);
    Ok(())
}

async fn wait_for_rendered(
    app: &mut TuiApp,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
    tx: &mpsc::UnboundedSender<TuiMessage>,
    needle: &str,
) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if render_to_text(app, 140, 38).contains(needle) {
                return;
            }
            let message = rx.recv().await.expect("TUI message channel closed");
            app.handle_tui_message_with_sender(message, tx);
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {needle:?}"));
}

async fn wait_for_chat_idle(
    app: &mut TuiApp,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
    tx: &mpsc::UnboundedSender<TuiMessage>,
) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while app
            .focused_chat()
            .is_some_and(|chat| chat.status.is_running())
        {
            let message = rx.recv().await.expect("TUI message channel closed");
            app.handle_tui_message_with_sender(message, tx);
        }
    })
    .await
    .expect("timed out waiting for OpenCode chat turn");
}

#[tokio::test]
#[ignore = "requires authenticated opencode acp; runs against a disposable repository"]
async fn live_opencode_native_chat_and_restore() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harnesses": { "enabled": ["opencode"] },
            "harness_profiles": {
                "live": {
                    "harness": "opencode",
                    "model": "opencode/deepseek-v4.1-flash-free",
                    "approval_policy": "ask_user"
                }
            },
            "roles": {
                "ask": "live",
                "plan": "live",
                "implement": "live",
                "review": "live",
                "git": "live",
                "git_conflict_resolution": "live"
            }
        }"#,
    );
    crate::opencode_trust::trust_opencode_repository_only(&root).unwrap();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer
        .set_prompt("Reply with exactly: live chat ok. Do not use any tools.".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    tokio::time::timeout(Duration::from_secs(180), async {
        while app
            .focused_chat()
            .is_some_and(|chat| chat.status.is_running())
        {
            let message = rx.recv().await.expect("TUI message channel closed");
            app.handle_tui_message_with_sender(message, &tx);
        }
    })
    .await
    .expect("timed out waiting for live OpenCode chat");
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let text = render_to_text(&mut app, 140, 38);
    assert!(text.to_ascii_lowercase().contains("live chat ok"), "{text}");
    let session_id = app.focused_chat().unwrap().session_id;
    let record = load_interactive_sessions(&root)
        .unwrap()
        .into_iter()
        .find(|record| record.id == session_id)
        .expect("saved live OpenCode chat");
    assert_eq!(record.harness, InteractiveHarness::OpenCode);
    assert_eq!(record.acp, Some(true));
    let turn = record.turns.last().unwrap();
    assert_eq!(
        turn.status,
        crate::tui::interactive_sessions::InteractiveSessionTurnStatus::Completed
    );
    assert!(turn.usage.tokens_read > 0);
    assert!(turn.request_usage.iter().any(|usage| {
        usage.provider.as_deref() == Some("opencode")
            && usage.model_id.as_deref() == Some("opencode/deepseek-v4.1-flash-free")
    }));
    drop(app);
    let mut reopened = test_app(root.clone());
    reopened.open_interactive_session_card(session_id);
    let text = render_to_text(&mut reopened, 140, 38);
    assert!(text.to_ascii_lowercase().contains("live chat ok"), "{text}");
}

#[tokio::test]
async fn opencode_ask_continuation_is_read_only_and_falls_back_on_provider_mismatch() {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original question", "Saved answer");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.steps[0].harness = Some(HarnessKind::OpenCode);
    store.replace_metadata(&metadata).unwrap();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.continue_ask(id);
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    fs::write(root.join("notes.md"), "snapshot").unwrap();
    app.composer.set_prompt("/attach notes.md".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    for _ in 0..2 {
        tokio::time::timeout(Duration::from_secs(5), async {
            while matches!(
                app.opencode_view,
                Some(super::super::opencode::View::Loading(_))
            ) {
                app.handle_tui_message_with_sender(rx.recv().await.unwrap(), &tx);
            }
        })
        .await
        .unwrap();
        assert!(app.opencode_view.is_some(), "{:?}", app.error_message);
        app.handle_key(enter, &tx, &logs).unwrap();
    }
    assert_eq!(app.composer.text_files.len(), 1);
    fs::write(root.join("notes.md"), "changed").unwrap();
    app.composer.set_prompt("First follow-up".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    opencode_prompt_frame(&mut app, "First follow-up", 0);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let text = render_to_text(&mut app, 140, 38);
    assert!(text.contains("OpenCode chat reply"), "{text}");
    let key = app.focused_ask().unwrap();
    let dir = key.dir(&root);
    let acp_path = dir.join("acp.json");
    let saved: crate::acp::Session = read_json(&acp_path).unwrap();
    assert_eq!(saved.provider, Some(HarnessKind::OpenCode));
    assert_eq!(saved.current_value("mode"), Some("forgra-readonly"));
    let record = key.load(&root).unwrap().unwrap();
    assert_eq!(record.harness, InteractiveHarness::OpenCode);
    assert_eq!(record.acp, Some(true));
    assert_eq!(
        record.turns.last().unwrap().status,
        crate::tui::interactive_sessions::InteractiveSessionTurnStatus::Completed
    );

    let mut mismatched: serde_json::Value = read_json(&acp_path).unwrap();
    mismatched["provider"] = serde_json::json!("antigravity");
    crate::artifacts::write_json(&acp_path, &mismatched).unwrap();
    app.composer.set_prompt("Second follow-up".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let text = render_to_text(&mut app, 140, 38);
    assert!(text.contains("OpenCode chat reply"), "{text}");
    let repaired: crate::acp::Session = read_json(&acp_path).unwrap();
    assert_eq!(repaired.provider, Some(HarnessKind::OpenCode));
    assert_eq!(repaired.current_value("mode"), Some("forgra-readonly"));
}

#[tokio::test]
async fn opencode_native_chat_proposal_steering_compaction_usage_and_restore() {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root).unwrap();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Plan, 0);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);

    app.composer.set_prompt("propose a plan".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert!(app.plan_ready());
    let session_id = app.focused_chat().unwrap().session_id;
    let text = render_to_text(&mut app, 140, 38);
    assert!(text.contains("OpenCode"), "{text}");
    assert!(text.contains("Implement this plan?"), "{text}");

    app.handle_key(enter, &tx, &logs).unwrap();
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert!(
        render_to_text(&mut app, 140, 38).contains("OpenCode chat reply"),
        "{:?}",
        app.error_message
    );

    app.composer.set_prompt("WAIT_STEER".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    wait_for_rendered(&mut app, &mut rx, &tx, "working").await;
    let chat = app.focused_chat().unwrap();
    let live_key = interactive_turn_live_key(
        chat.session_id,
        chat.active_turn_index.expect("running chat turn index"),
    );
    let snapshot = app
        .live_acp_usage
        .snapshot(&live_key)
        .expect("running OpenCode chat live usage snapshot");
    assert_eq!(snapshot.provider, crate::acp::provider::Provider::OpenCode);
    assert!(!snapshot.prompts.is_empty());
    app.composer.set_prompt("adjust the work".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let text = render_to_text(&mut app, 140, 38);
    assert!(text.contains("steered ok"), "{text}");

    app.composer.set_prompt("/compact".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let text = render_to_text(&mut app, 140, 38);
    assert!(
        text.contains("Context compacted") || text.contains("Compaction"),
        "{text}"
    );

    let record = load_interactive_sessions(&root)
        .unwrap()
        .into_iter()
        .find(|record| record.id == session_id)
        .expect("saved OpenCode chat");
    assert_eq!(record.harness, InteractiveHarness::OpenCode);
    assert_eq!(record.acp, Some(true));
    assert_eq!(
        record.status,
        crate::tui::interactive_sessions::InteractiveSessionStatus::Completed
    );
    let compact_turn = record.turns.last().unwrap();
    assert_eq!(
        compact_turn.status,
        crate::tui::interactive_sessions::InteractiveSessionTurnStatus::Completed
    );
    assert_eq!(compact_turn.usage.tokens_read, 10);
    assert_eq!(compact_turn.usage.tokens_written, 4);
    let usage = compact_turn
        .request_usage
        .iter()
        .find(|record| record.provider.as_deref() == Some("opencode"))
        .expect("recorded OpenCode provider usage");
    let reported = usage
        .reported_turn_usd
        .as_ref()
        .and_then(|n| n.as_f64())
        .expect("reported OpenCode USD");
    assert!((reported - 0.20).abs() < 1e-6, "{reported}");
    assert_eq!(compact_turn.usage.context_window_compactions, 1);
    let saved_acp: crate::acp::Session =
        read_json(interactive_session_dir(&root, session_id).join("acp.json")).unwrap();
    assert_eq!(saved_acp.provider, Some(HarnessKind::OpenCode));
    assert_eq!(saved_acp.current_value("mode"), Some("build"));
    assert_eq!(
        saved_acp.opencode_context,
        Some(crate::acp::OpenCodeContext {
            used: 100,
            capacity: Some(1000),
            model_id: "opencode-go/deepseek-v4.1-flash".into(),
        })
    );

    drop(app);
    let mut reopened = test_app(root.clone());
    validate_restored_chat(&mut reopened).await;
    reopened.open_interactive_session_card(session_id);
    let text = render_to_text(&mut reopened, 140, 38);
    assert!(
        text.contains("Context compacted") || text.contains("Compaction"),
        "{text}"
    );
    assert!(text.contains("Ctx 10%"), "{text}");

    assert!(reopened.focused_chat().unwrap().resolve_acp_defaults);
    let role = interactive_preset_role(reopened.composer.interactive_preset);
    let mut profile = crate::harness_config::default_profile_for_role(role);
    profile.harness = HarnessKind::OpenCode;
    profile.opencode_agent = Some("builder".into());
    reopened.forgra_config.roles.insert(role, "work".into());
    reopened
        .forgra_config
        .harness_profiles
        .insert("work".into(), profile);
    reopened.clear_chat_in_place();
    assert_eq!(
        reopened.composer.active_target_config().agent_selection,
        AgentSelection::Inherit
    );
    reopened
        .forgra_config
        .harness_profiles
        .get_mut("work")
        .unwrap()
        .opencode_agent = Some("updated".into());
    assert_eq!(
        reopened
            .effective_composer_target_config(
                InteractiveHarness::OpenCode,
                reopened.composer.interactive_preset,
            )
            .agent_selection,
        AgentSelection::Explicit("updated".into())
    );
}

#[test]
fn opencode_text_attachment_blocks_send_after_harness_switch() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let file = super::super::opencode::Snapshot::sample();
    app.composer.text_files.push(file.clone());
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.persist_composer_config();
    assert_eq!(
        app.focused_chat().unwrap().harness,
        InteractiveHarness::Codex
    );
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    for prompt in ["", "use the file"] {
        app.composer.set_prompt(prompt.into());
        app.handle_key(enter, &tx, &logs).unwrap();
        assert!(app.error_message.as_deref().unwrap().contains("OpenCode"));
        assert_eq!(app.composer.prompt, prompt);
        assert_eq!(app.composer.text_files, std::slice::from_ref(&file));
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    }
}

#[test]
fn opencode_agent_picker_cold_warm_typing_and_repaint_are_disk_free() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (tx, log) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    app.pick_agent();
    for c in ['b', 'u'] {
        let _ = render_to_buffer(&mut app, 100, 24);
        app.handle_key(
            KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            &tx,
            &log,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
        &tx,
        &log,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .active_target_config()
            .harness_options()
            .opencode_agent
            .as_deref(),
        Some("bu")
    );
}

#[tokio::test]
async fn opencode_fork_preserves_local_history_and_draft() {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root).unwrap();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (log, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    app.composer.set_prompt("original".into());
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    let parent = app.focused_chat().unwrap().session_id;
    app.composer.chat_approval = Some(ApprovalPolicy::Auto);
    app.composer.opencode_approval = Some(ApprovalPolicy::AskUser);
    app.fork_chat(&tx).unwrap();
    app.opencode_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx)
        .unwrap();
    app.composer.set_prompt("preserve this draft".into());
    tokio::time::timeout(Duration::from_secs(12), async {
        while app.opencode_fork.is_some() {
            app.handle_tui_message_with_sender(rx.recv().await.unwrap(), &tx);
        }
    })
    .await
    .unwrap();
    assert_eq!(app.focused_chat().unwrap().session_id, parent);
    assert_eq!(app.composer.prompt, "preserve this draft");
    assert!(
        app.interactive_sessions
            .iter()
            .any(|r| r.linked_session == Some(parent))
    );
    app.composer.clear_prompt();
    app.fork_chat(&tx).unwrap();
    app.opencode_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx)
        .unwrap();
    // Quit without processing the completion message.
    app.drain_opencode_fork().await.unwrap();
    assert_eq!(
        load_interactive_sessions(&root)
            .unwrap()
            .iter()
            .filter(|r| r.linked_session == Some(parent))
            .count(),
        2
    );
    app.fork_chat(&tx).unwrap();
    tokio::time::timeout(Duration::from_secs(12), async {
        while app.opencode_view.is_some() {
            app.handle_tui_message_with_sender(rx.recv().await.unwrap(), &tx);
        }
    })
    .await
    .unwrap();
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let child = app.focused_chat().unwrap();
    assert_ne!(child.session_id, parent);
    assert_eq!(app.composer.chat_approval, Some(ApprovalPolicy::Auto));
    assert_eq!(app.composer.opencode_approval, None);
    let fork = app
        .interactive_sessions
        .iter()
        .find(|r| r.id == child.session_id)
        .unwrap();
    assert_eq!(fork.linked_session, Some(parent));
    assert!(fork.turns.is_empty());
    let path = fork.transcript_path.clone().unwrap();
    cleanup_interactive_session(&root, parent).unwrap();
    assert!(
        std::fs::read_to_string(path)
            .unwrap()
            .contains("OpenCode chat reply")
    );
}

#[test]
fn opencode_file_picker_cold_warm_no_io() {
    use super::super::opencode::{FilePicker, View};
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (tx, log) = test_channels();
    app.opencode_view = Some(View::Files(FilePicker::new(
        (0..20000).map(|i| format!("dir/file-{i}")).collect(),
        String::new(),
    )));
    let _guard = super::super::guarded_fs::forbid_io();
    for code in [
        KeyCode::Char('f'),
        KeyCode::Down,
        KeyCode::Backspace,
        KeyCode::Esc,
    ] {
        let _ = render_to_buffer(&mut app, 100, 24);
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap();
    }
    assert!(app.opencode_view.is_none());
}

#[tokio::test]
async fn opencode_loading_escape_cancels_reads_and_detaches_forks() {
    use super::super::opencode::View;
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (tx, _) = test_channels();
    let id = Uuid::new_v4();
    let token = CancellationToken::new();
    app.opencode_read = Some(token.clone());
    app.opencode_view = Some(View::Loading(id));
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    app.opencode_key(esc, &tx).unwrap();
    assert!(token.is_cancelled());
    app.opencode_result(id, Err(anyhow::anyhow!("stale")));
    assert!(app.error_message.is_none());
    app.opencode_fork = Some((id, tokio::spawn(async { Ok(()) })));
    app.opencode_view = Some(View::Loading(id));
    app.composer.set_prompt("draft".into());
    app.opencode_key(esc, &tx).unwrap();
    assert_eq!(app.opencode_fork.as_ref().unwrap().0, id);
    assert!(app.opencode_view.is_none());
    app.opencode_result(id, Err(anyhow::anyhow!("fork failed")));
    assert_eq!(app.error_message.as_deref(), Some("fork failed"));
    assert_eq!(app.composer.prompt, "draft");
}

#[test]
fn session_usage_invalidation_preserves_unrelated_periods() {
    use super::super::task_cost::PricingPeriod;
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    for id in [a, b] {
        for period in [PricingPeriod::Verified, PricingPeriod::JanuaryRates] {
            app.interactive_session_usage_cache
                .insert((id, period), Default::default());
        }
    }
    app.invalidate_session_usage(a);
    assert_eq!(app.interactive_session_usage_cache.len(), 2);
    assert!(
        app.interactive_session_usage_cache
            .keys()
            .all(|(id, _)| *id == b)
    );
}

#[test]
fn opencode_agent_intent_round_trips_and_plan_command_skips_template() {
    let (_temp, root) = temp_root();
    let mut options = codex_launch_options("/provider inspect");
    options.preset = InteractivePreset::Plan;
    options.provider_command = true;
    for selection in [
        AgentSelection::Inherit,
        AgentSelection::ProviderDefault,
        AgentSelection::Explicit("builder".into()),
    ] {
        options.agent_selection = Some(selection.clone());
        let saved = serde_json::to_value(&options).unwrap();
        let restored: InteractiveLaunchOptions = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.agent_selection, Some(selection));
        let (prepared, _) = catalog_interactive_launch_options(&root, restored).unwrap();
        assert_eq!(prepared.prompt, "/provider inspect");
        assert!(prepared.provider_command);
    }
}

#[tokio::test]
async fn opencode_plan_provider_commands_are_separate_read_only_turns() {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root).unwrap();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("start".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    app.composer.interactive_preset = InteractivePreset::Plan;
    for (index, command) in ["/provider inspect-demo extra", "/inspect-demo extra"]
        .into_iter()
        .enumerate()
    {
        app.composer.set_prompt(command.into());
        app.handle_key(enter, &tx, &logs).unwrap();
        wait_for_chat_idle(&mut app, &mut rx, &tx).await;
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        assert!(!app.plan_ready());
        let record = &app.interactive_sessions[0];
        assert_eq!(record.turns.len(), index + 2);
        assert!(record.last_replay().unwrap().provider_command);
    }
    for command in ["/fresh", "/provider unavailable"] {
        app.composer.set_prompt(command.into());
        app.handle_key(enter, &tx, &logs).unwrap();
        assert_eq!(app.composer.prompt, command);
        assert!(app.error_message.is_some());
        assert_eq!(app.interactive_sessions[0].turns.len(), 3);
    }
    let launch = app.interactive_sessions[0]
        .turns
        .last_mut()
        .unwrap()
        .acp_launch
        .as_mut()
        .unwrap();
    let mut legacy = serde_json::to_value(&*launch).unwrap();
    legacy.as_object_mut().unwrap().remove("provider_command");
    legacy["prompt"] = json!("/inspect-demo extra");
    *launch = serde_json::from_value(legacy).unwrap();
    app.composer.set_prompt("/fresh".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert_eq!(app.composer.prompt, "/fresh");
    assert_eq!(
        app.error_message.as_deref(),
        Some("Re-enter the provider command explicitly.")
    );
}

const CHAT_FULL: &str = r#"{"roles":{"implement_medium":"work"},"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access"}}}"#;

#[tokio::test]
async fn opencode_nested_full_access_chat() -> anyhow::Result<()> {
    let provider_cwds = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    let nested = root.join("Hash_Suite");
    fs::create_dir(&nested)?;
    write_forgra_config(&root, CHAT_FULL);
    let config = crate::harness_config::load_validated_forgra_config(&root)?;
    crate::opencode_trust::trust_opencode_config(&root, &config)?;
    let mut app = test_app(nested.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    for prompt in ["/opencode", "hello"] {
        app.composer.set_prompt(prompt.into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
    }
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert_eq!(app.focused_chat().unwrap().cwd, nested);
    assert!(provider_cwds().contains(&nested.to_string()));
    let text = render_to_text(&mut app, 140, 38);
    assert!(text.contains("OpenCode chat reply"), "{text}");
    Ok(())
}

#[tokio::test]
async fn opencode_chat_confirmation_tracks_target_and_preserves_draft() -> anyhow::Result<()> {
    use crate::opencode_trust::*;
    let (_temp, root) = temp_git_root();
    let (_other, target) = temp_git_root();
    write_forgra_config(&root, CHAT_FULL);
    write_forgra_config(&target, CHAT_FULL);
    trust_opencode_config(
        &root,
        &crate::harness_config::load_validated_forgra_config(&root)?,
    )?;
    let mut app = test_app(root.clone());
    app.target_input = target.to_string();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let (tx, logs) = test_channels();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    app.composer.set_prompt("keep this".into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(render_to_text(&mut app, 160, 40).contains("OpenCode Repository Trust"));
    app.handle_key(enter, &tx, &logs)?;
    assert!(!repo_is_trusted(&target));
    assert_eq!(app.composer.prompt, "keep this");
    trust_opencode_repository_only(&target)?;
    app.handle_key(enter, &tx, &logs)?;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 160, 40);
            assert!(
                text.contains("Trust Full Access") && text.contains("Provider default"),
                "{text}"
            );
        }
    }
    app.handle_key(down, &tx, &logs)?;
    app.handle_key(down, &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.opencode_view.is_none());
    assert_eq!(app.composer.prompt, "keep this");
    app.handle_key(enter, &tx, &logs)?;
    render_to_text(&mut app, 160, 40);
    app.handle_key(down, &tx, &logs)?;
    write_forgra_config(&target, &CHAT_FULL.replace("work", "other"));
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.error_message.take().unwrap().contains("changed"));
    assert!(!launch_trust_for_repo(&target).full_access);
    write_forgra_config(&target, "{}");
    // Explicit Full Access still asks for trust guidance when the target
    // repository defines no eligible profile.
    app.composer.chat_approval = Some(ApprovalPolicy::FullAccess);
    app.handle_key(enter, &tx, &logs)?;
    let text = render_to_text(&mut app, 160, 40);
    assert!(text.contains("Trust Full Access for this agent"), "{text}");
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)?;
    write_forgra_config(&target, "{");
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.error_message.take().unwrap().contains("config.json"));
    assert_eq!(app.composer.prompt, "keep this");
    write_forgra_config(&target, CHAT_FULL);
    fs::write(trust_path_for_repo(&target)?, "{")?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.error_message.take().unwrap().contains("trust"));
    assert_eq!(app.composer.prompt, "keep this");
    assert!(app.focused_chat().unwrap().is_draft);
    Ok(())
}

#[test]
fn opencode_clear_plan_keeps_ask_user_over_trusted_full_access() -> anyhow::Result<()> {
    for background in [false, true] {
        let (_temp, root) = temp_git_root();
        write_forgra_config(&root, CHAT_FULL);
        let config = crate::harness_config::load_validated_forgra_config(&root)?;
        crate::opencode_trust::trust_opencode_config(&root, &config)?;
        let (mut app, tx, _logs, _) = open_test_plan_for(root, InteractiveHarness::OpenCode);
        app.composer.chat_approval = Some(ApprovalPolicy::AskUser);
        plan_number_key(&mut app, &tx, '2');
        let pending = app.pending_plan_choice.clone().unwrap();
        if background {
            app.open_core_tab(MainView::Dashboard);
        }
        app.service_pending_plan_choice(pending.deadline, &tx)?;
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1, "{:?}", app.error_message);
        assert_eq!(
            launches[0].harness_options.approval_policy,
            Some(ApprovalPolicy::AskUser)
        );
    }
    Ok(())
}

#[test]
fn opencode_background_plan_rechecks_consent_without_switching_tabs() -> anyhow::Result<()> {
    use crate::opencode_trust::*;
    for (choice, ask) in [
        (PlanChoice::ImplementCurrent, false),
        (PlanChoice::ImplementClear, false),
        (PlanChoice::ImplementClear, true),
    ] {
        let current = choice == PlanChoice::ImplementCurrent;
        let eligible = !current;
        let (_temp, root) = writable_chat_root(InteractiveHarness::OpenCode);
        if eligible {
            write_forgra_config(&root, CHAT_FULL);
        }
        let (mut app, tx, logs, origin) =
            open_test_plan_for(root.clone(), InteractiveHarness::OpenCode);
        if ask {
            app.codex_session_tab_mut_by_id(origin).unwrap().ask = Some(super::super::AskKey {
                task: Uuid::new_v4(),
                sequence: 0,
            });
        }
        app.composer.chat_approval = Some(ApprovalPolicy::FullAccess);
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        if current {
            app.handle_key(down, &tx, &logs)?;
        }
        plan_number_key(&mut app, &tx, if current { '1' } else { '2' });
        let pending = app.pending_plan_choice.clone().unwrap();
        app.open_core_tab(MainView::Dashboard);
        let active = app.active_pane_tab_id();
        let approval = app.composer.chat_approval;
        app.service_pending_plan_choice(pending.deadline, &tx)?;
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        let text = render_to_text(&mut app, 160, 40);
        assert!(
            text.contains("Ask User") && text.contains("Cancel"),
            "{text}"
        );
        assert!(text.contains("Trust Full Access"));
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        if eligible {
            app.handle_key(down, &tx, &logs)?;
            if !ask {
                write_forgra_config(&root, &CHAT_FULL.replace("work", "different"));
                app.handle_key(enter, &tx, &logs)?;
                assert!(app.error_message.take().unwrap().contains("changed"));
                assert!(!launch_trust_for_repo(&root).full_access);
                assert!(app.captured_chat_launches.unwrap().is_empty());
                continue;
            }
        }
        app.handle_key(enter, &tx, &logs)?;
        assert_eq!(app.active_pane_tab_id(), active);
        assert_eq!(app.composer.chat_approval, approval);
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1, "{:?}", app.error_message);
        let expected = if eligible {
            ApprovalPolicy::FullAccess
        } else {
            ApprovalPolicy::AskUser
        };
        assert_eq!(launches[0].harness_options.approval_policy, Some(expected));
        assert!(!launch_trust_for_repo(&root).full_access);
    }
    Ok(())
}

#[test]
fn opencode_managed_review_uses_owner_profile() -> anyhow::Result<()> {
    use crate::opencode_trust::*;
    let (_temp, root) = temp_git_root();
    let review = CHAT_FULL.replace("implement_medium", "review_high");
    write_forgra_config(&root, &review);
    let config = crate::harness_config::load_validated_forgra_config(&root)?;
    trust_opencode_config(&root, &config)?;
    let managed = crate::git::GitRepo::require(&root)?
        .acquire_pooled_worktree(Uuid::new_v4(), "implement")?;
    let scope = || super::super::ReviewScope::load(&managed, InteractiveHarness::OpenCode, None);
    assert!(scope()?.trusted()?);
    write_forgra_config(&managed, &review);
    assert!(scope()?.trusted()?);
    write_forgra_config(&managed, &review.replace("work", "different"));
    assert!(scope()?.trusted()?);
    let app = test_app(root.clone());
    let mut launch = codex_launch_options("inspect");
    launch.preset = InteractivePreset::Review;
    launch.capture_permissions(&managed, InteractiveHarness::OpenCode, &app.composer)?;
    launch.verify_permissions(&managed)?;
    revoke_opencode_profile_trust(&root, "work")?;
    // A writable grant for the same primary agent cannot authorize Review.
    let chat = chat::Scope::load(&managed, HarnessRole::ImplementMedium, None)?;
    chat.grant(true)?;
    assert!(!scope()?.trusted()?);
    assert!(launch.verify_permissions(&managed).is_err());
    scope()?.grant(&managed)?;
    assert!(scope()?.trusted()?);
    launch.capture_permissions(&managed, InteractiveHarness::OpenCode, &app.composer)?;
    launch.verify_permissions(&managed)?;
    super::super::revoke_review(&root)?;
    assert!(launch.verify_permissions(&managed).is_err());
    assert!(chat::Scope::load(&managed, HarnessRole::ImplementMedium, None)?.authorized());
    Ok(())
}

#[test]
fn opencode_agent_grant_follows_workspace_ownership() -> anyhow::Result<()> {
    use crate::opencode_trust::*;
    let (_temp, root) = temp_git_root();
    let role = HarnessRole::ImplementMedium;
    write_forgra_config(&root, CHAT_FULL);
    trust_opencode_repository_only(&root)?;
    let managed = crate::git::GitRepo::require(&root)?
        .acquire_pooled_worktree(Uuid::new_v4(), "implement")?;
    let nested = managed.join("nested");
    fs::create_dir_all(&nested)?;
    let scope = AgentScope::load(&nested, role, Some("build"))?;
    scope.grant(&nested)?;
    let chat = |cwd: &Utf8Path| chat::Scope::load(cwd, role, Some("chat-agent"));
    chat(&nested)?.grant(true)?;
    assert!(chat(&root)?.authorized());
    assert_ne!(chat(&nested)?.launch_id(), chat(&root)?.launch_id());
    let queued = chat(&nested)?.authorization();
    assert!(queued.verify(&chat(&root)?, true).is_err());
    assert!(AgentScope::load(&root, role, Some("build"))?.trusted());
    assert!(!AgentScope::load(&nested, role, None)?.trusted());
    assert!(!AgentScope::load(&root, role, Some("other"))?.trusted());
    crate::test_support::init_git_repo(&nested);
    assert!(AgentScope::load(&nested, role, Some("build")).is_err());
    trust_opencode_repository_only(&nested)?;
    assert!(!AgentScope::load(&nested, role, Some("build"))?.eligible());
    let linked = root.join("linked");
    crate::git::run_git_status_at(
        &root,
        ["worktree", "add", "--detach", linked.as_str(), "HEAD"],
    )?;
    assert!(!AgentScope::load(&linked, role, Some("build"))?.eligible());
    assert!(chat(&linked)?.authorized());
    assert!(!chat(&nested)?.authorized());
    let unrelated = managed.parent().unwrap().join("unrelated");
    let separate = root.join("unrelated-metadata");
    crate::git::run_git_status_at(
        &root,
        [
            "init",
            "--separate-git-dir",
            separate.as_str(),
            unrelated.as_str(),
        ],
    )?;
    assert!(chat(&unrelated).is_err());
    let error = AgentScope::load(&unrelated, role, Some("build")).unwrap_err();
    assert!(format!("{error:#}").contains("Cannot verify Forgra-managed worktree owner"));
    assert!(AgentScope::load(&managed, role, Some("build"))?.trusted());
    revoke_opencode_profile_trust(&root, "work")?;
    assert!(chat(&managed)?.authorized());
    assert!(!AgentScope::load(&root, role, Some("build"))?.trusted());
    Ok(())
}

#[test]
fn opencode_running_chat_queues_a_newly_trusted_agent() -> anyhow::Result<()> {
    use crate::opencode_trust::*;
    let (_temp, root) = temp_git_root();
    write_forgra_config(&root, CHAT_FULL);
    trust_opencode_config(
        &root,
        &crate::harness_config::load_validated_forgra_config(&root)?,
    )?;
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let id = app.active_pane_tab_id().unwrap();
    app.composer.set_prompt("start".into());
    app.handle_key(enter, &tx, &logs)?;
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.composer.set_prompt("same agent".into());
    app.handle_key(enter, &tx, &logs)?;
    assert_eq!(app.interactive_sessions[0].turns[0].steering.len(), 1);
    app.composer.active_target_config_mut().agent_selection =
        AgentSelection::Explicit("builder".into());
    app.composer.set_prompt("different agent".into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(render_to_text(&mut app, 160, 40).contains("Trust Full Access"));
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    assert_eq!(app.interactive_sessions[0].turns[0].steering.len(), 1);
    let queue = &app.focused_chat().unwrap().queued_turns;
    assert_eq!(queue.len(), 1, "{:?}", app.error_message);
    assert_eq!(
        queue[0].harness_options.opencode_agent.as_deref(),
        Some("builder")
    );
    let scope = chat::Scope::load(&root, HarnessRole::ImplementMedium, Some("builder"))?;
    assert!(scope.authorized());
    assert_eq!(queue[0].opencode_scope(), Some(&scope.authorization()));
    // Trust can change while the same-agent correction's dispatch is being saved.
    let record = &app.interactive_sessions[0];
    let session = record.id;
    let correction = record.turns[0].steering[0].id;
    use crate::acp::Delivery;
    for status in [Delivery::Dispatched, Delivery::NotSent] {
        let (saved, mut result) = tokio::sync::oneshot::channel();
        app.handle_codex_session_event(
            id,
            CodexSessionEvent::Delivery {
                session,
                id: correction,
                status,
                saved,
            },
        );
        result.try_recv()??;
    }
    app.handle_codex_session_event(id, CodexSessionEvent::Stopped);
    assert_eq!(
        app.interactive_sessions[0].turns[0].steering[0].status,
        Delivery::NotSent
    );
    Ok(())
}

#[test]
fn opencode_fresh_persists_attachments_only_on_confirmation() -> anyhow::Result<()> {
    let (_temp, root) = writable_chat_root(InteractiveHarness::OpenCode);
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("original".into());
    app.handle_key(enter, &tx, &logs)?;
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
    app.composer.chat_approval = Some(ApprovalPolicy::FullAccess);
    app.composer.set_prompt("/fresh replacement".into());
    app.composer
        .text_files
        .push(super::super::opencode::Snapshot::sample());
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 4))?;
    let attachments = interactive_transcript_dir(&root).join("attachments");
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.opencode_view.is_some(), "{:?}", app.error_message);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)?;
    assert_eq!(app.composer.prompt, "/fresh replacement");
    assert_eq!(app.composer.text_files.len(), 1);
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert!(!attachments.exists());
    app.handle_key(enter, &tx, &logs)?;
    assert!(render_to_text(&mut app, 160, 40).contains("Ask User"));
    app.handle_key(enter, &tx, &logs)?;
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches.len(), 2, "{:?}", app.error_message);
    assert_eq!(fs::read_dir(attachments)?.count(), 2);
    assert!(launches[1].image_attachments[0].path.is_file());
    assert_eq!(launches[1].text_files[0].load(&root, None)?, "approved");
    Ok(())
}

#[test]
fn opencode_cross_repository_chat_grants_only_selected_agent() -> anyhow::Result<()> {
    use crate::opencode_trust::*;
    let (_temp, root) = temp_git_root();
    let (_other, target) = temp_git_root();
    let role = HarnessRole::ImplementMedium;
    for dir in [&root, &target] {
        write_forgra_config(dir, CHAT_FULL);
        trust_opencode_repository_only(dir)?;
    }
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.target_input = target.to_string();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    app.composer.active_target_config_mut().agent_selection =
        AgentSelection::Explicit("builder".into());
    app.composer.set_prompt("run".into());
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    app.handle_key(enter, &tx, &logs)?;
    let text = render_to_text(&mut app, 160, 40);
    assert!(
        text.contains("builder") && text.contains(target.as_str()),
        "{text}"
    );
    app.handle_key(down, &tx, &logs)?;
    app.composer.active_target_config_mut().agent_selection = AgentSelection::ProviderDefault;
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.error_message.take().unwrap().contains("changed"));
    assert!(!launch_trust_for_repo(&target).full_access);
    app.composer.active_target_config_mut().agent_selection =
        AgentSelection::Explicit("builder".into());
    app.handle_key(enter, &tx, &logs)?;
    render_to_text(&mut app, 160, 40);
    app.handle_key(down, &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches.len(), 1, "{:?}", app.error_message);
    assert_eq!(
        launches[0].harness_options.opencode_agent.as_deref(),
        Some("builder")
    );
    let granted = chat::Scope::load(&target, role, Some("builder"))?;
    assert!(granted.authorized());
    assert_eq!(launches[0].opencode_scope(), Some(&granted.authorization()));
    assert!(!AgentScope::load(&target, role, None)?.trusted());
    assert!(!AgentScope::load(&root, role, Some("builder"))?.trusted());
    Ok(())
}

#[tokio::test]
async fn opencode_chat_ask_user_without_eligible_profile() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = writable_chat_root(InteractiveHarness::OpenCode);
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    app.composer.chat_approval = Some(ApprovalPolicy::FullAccess);
    app.composer.set_prompt("send with prompts".into());
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_key(enter, &tx, &logs)?;
    let text = render_to_text(&mut app, 160, 40);
    assert!(
        text.contains("Ask User") && text.contains("Trust Full Access"),
        "{text}"
    );
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let saved = load_interactive_sessions(&root)?;
    assert_eq!(saved[0].turns.len(), 1);
    let turn = &saved[0].turns[0];
    assert_eq!(
        turn.acp_launch
            .as_ref()
            .unwrap()
            .harness_options
            .approval_policy,
        Some(ApprovalPolicy::AskUser)
    );
    let approval = turn.approval.as_ref().unwrap();
    assert_eq!(approval.requested, ApprovalPolicy::FullAccess);
    assert_eq!(approval.effective, ApprovalPolicy::AskUser);
    let reason = approval.reason.as_deref().unwrap();
    assert!(reason.contains("repository trust"));
    assert!(fs::read_to_string(opencode_chat_transcript(&app))?.contains(reason));
    assert!(!crate::opencode_trust::launch_trust_for_repo(&root).full_access);
    Ok(())
}

const WARNING_PREFIX: &str = "Warning: OpenCode uses";
const OPENCODE_APPROVAL_WARNING: &str =
    "Locally allowed actions can bypass Forgra approval dialogs.";

fn opencode_warning_count(path: &Utf8Path) -> usize {
    fs::read_to_string(path)
        .unwrap_or_default()
        .matches(OPENCODE_APPROVAL_WARNING)
        .count()
}

fn opencode_chat_transcript(app: &TuiApp) -> Utf8PathBuf {
    app.focused_chat().unwrap().markdown_log_path.clone()
}

fn opencode_prompt_frame(app: &mut TuiApp, prompt: &str, warnings: usize) -> String {
    let _guard = super::super::guarded_fs::forbid_io();
    let frame = render_to_buffer(app, 180, 40);
    let text = buffer_area_text(
        &frame,
        app.layout.codex_session_transcript_body_hits[0].area,
    );
    assert_eq!(text.matches(WARNING_PREFIX).count(), warnings, "{text}");
    assert_eq!(text.matches(prompt).count(), 1, "{text}");
    if warnings > 0 {
        assert!(text.rfind(WARNING_PREFIX) < text.find(prompt), "{text}");
    }
    text
}

#[tokio::test]
async fn opencode_startup_frames_preserve_prompt_through_saved_history() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.set_side_panel_visible(false);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    app.composer.chat_approval = Some(ApprovalPolicy::ProviderAuto);
    for (previous, prompt) in ["first submission", "second submission"]
        .into_iter()
        .enumerate()
    {
        app.composer.set_prompt(prompt.into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        let initial = opencode_prompt_frame(&mut app, prompt, 1);
        assert_eq!(initial.matches("Approval:").count(), previous, "{initial}");
        assert_eq!(opencode_prompt_frame(&mut app, prompt, 1), initial);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            handle_terminal_event(&mut app, &tx, &logs, Event::Resize(96, 24))?;
            app.handle_key(
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
                &tx,
                &logs,
            )?;
            for _ in 0..2 {
                let frame = render_to_text(&mut app, 96, 24);
                assert_eq!(frame.matches(prompt).count(), 1, "{frame}");
                assert_eq!(frame.matches(WARNING_PREFIX).count(), 1, "{frame}");
            }
        }
        let mut notice = false;
        let mut dispatched = false;
        while app
            .focused_chat()
            .is_some_and(|chat| chat.status.is_running() || chat.history_request.is_some())
        {
            let message = receive_tui_message(&mut rx).await;
            if let TuiMessage::Session(TuiSessionMessage::CodexEvent { event, .. }) = &message {
                match event {
                    CodexSessionEvent::OpenCodeStartupNotice(_) => {
                        assert!(!dispatched && !notice);
                        notice = true;
                    }
                    CodexSessionEvent::PromptSent => {
                        assert!(notice);
                        dispatched = true;
                    }
                    _ => {}
                }
            }
            app.handle_tui_message_with_sender(message, &tx);
            assert!(app.error_message.is_none(), "{:?}", app.error_message);
            if !dispatched {
                let chat = app.focused_chat().unwrap();
                assert!(chat.history_request.is_none() && chat.pending_history.is_none());
                assert_eq!(chat.turn_body_bytes, 0);
            }
            let text = opencode_prompt_frame(&mut app, prompt, 1);
            assert_eq!(
                text.matches("Approval:").count(),
                previous + usize::from(notice),
                "{text}"
            );
            if notice {
                assert!(
                    text.find(WARNING_PREFIX) < text.rfind("Approval:"),
                    "{text}"
                );
                assert!(text.rfind("Approval:") < text.find(prompt), "{text}");
            }
        }
        assert!(dispatched);
        let chat = app.focused_chat().unwrap();
        assert!(chat.history.is_some() && chat.semantic_transcript.is_empty());
        assert_eq!(opencode_warning_count(&chat.markdown_log_path), 1);
        assert_eq!(app.composer.prompt, "x");
    }
    Ok(())
}

#[test]
fn opencode_startup_notice_preserves_scrolled_prompt_selection() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let prompt = (1..=40)
        .map(|i| format!("prompt line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.composer.set_prompt(prompt);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;

    let _guard = super::super::guarded_fs::forbid_io();
    let tail = render_to_text(&mut app, 100, 20);
    assert!(tail.contains("prompt line 40") && !tail.contains(WARNING_PREFIX));
    app.scroll_codex_session_by_id(id, -4);
    let frame = render_to_buffer(&mut app, 100, 20);
    let area = app.layout.codex_session_transcript_body_hits[0].area;
    let (x, y) = text_position_in_area(&frame, area, "prompt line").unwrap();
    assert!(app.handle_codex_session_transcript_mouse_down(x, y));
    assert!(app.handle_codex_session_transcript_mouse_drag(x + 13, y));
    app.finish_codex_session_transcript_selection_drag();
    let selected = |app: &TuiApp| {
        let range = app
            .codex_session_transcript_selection
            .as_ref()
            .unwrap()
            .range();
        let cache = app.focused_chat().unwrap().render_cache.as_ref().unwrap();
        cache.body.selected_text(range).unwrap()
    };
    let before = selected(&app);
    let generation = app.focused_chat().unwrap().turn_generation;
    for turn in [generation - 1, generation] {
        let notice = TranscriptEvent::tool_output(
            Some("approval".into()),
            Some("opencode".into()),
            "Startup approval",
        );
        app.handle_codex_session_event_with_sender(
            id,
            turn,
            CodexSessionEvent::OpenCodeStartupNotice(notice),
            None,
        );
        let frame = render_to_buffer(&mut app, 100, 20);
        assert_eq!(
            text_position_in_area(&frame, area, "prompt line"),
            Some((x, y))
        );
        assert_eq!(selected(&app), before);
        assert!(!app.focused_chat().unwrap().follow_tail);
    }
    app.scroll_codex_session_by_id(id, -100);
    let top = render_to_text(&mut app, 100, 20);
    assert_eq!(top.matches("Startup approval").count(), 1, "{top}");
    assert!(
        top.contains(WARNING_PREFIX) && top.contains("> prompt line 1"),
        "{top}"
    );
    Ok(())
}

#[test]
fn opencode_failed_startup_restores_input_and_removes_provisional_warning() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("unsent text".into());
    app.handle_key(enter, &tx, &logs)?;
    opencode_prompt_frame(&mut app, "unsent text", 1);
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::Failed {
            error: "startup failed".into(),
        },
    );
    let chat = app.focused_chat().unwrap();
    assert!(chat.is_draft && chat.semantic_transcript.is_empty());
    assert_eq!(app.composer.prompt, "unsent text");
    app.error_message = None;
    app.composer.set_prompt("/review inspect startup".into());
    app.handle_key(enter, &tx, &logs)?;
    opencode_prompt_frame(&mut app, "inspect startup", 0);
    Ok(())
}

#[tokio::test]
async fn opencode_failed_follow_up_does_not_revive_old_history_request() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let (history_tx, mut history_rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(history_tx);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Plan, 0);
    app.composer.set_prompt("first plan".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    let old_request = app.focused_chat().unwrap().history_request.unwrap();

    // The provider no longer offers the command when it resumes the session.
    app.set_chat_preset(InteractivePreset::Default);
    let prompt = "/provider unavailable";
    app.composer.set_prompt(prompt.into());
    let mut options = codex_launch_options(prompt);
    options.provider_command = true;
    assert!(app.submit_focused_codex_session_turn(options, &tx));
    app.composer.clear_prompt();
    opencode_prompt_frame(&mut app, prompt, 1);
    while app.focused_chat().unwrap().history_request == Some(old_request) {
        app.handle_tui_message(receive_tui_message(&mut history_rx).await);
    }
    opencode_prompt_frame(&mut app, prompt, 1);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    let error = app.error_message.take().unwrap();
    assert!(error.contains("unavailable in current session"), "{error}");
    assert_eq!(app.composer.prompt, prompt);
    assert_ne!(
        app.focused_chat().unwrap().history_request,
        Some(old_request)
    );
    assert_eq!(opencode_warning_count(&opencode_chat_transcript(&app)), 1);

    app.composer.set_prompt("retry turn".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    while app.focused_chat().unwrap().history_request.is_some() {
        app.handle_tui_message(receive_tui_message(&mut history_rx).await);
    }
    let text = opencode_prompt_frame(&mut app, "retry turn", 1);
    assert!(!text.contains(prompt), "{text}");
    assert_eq!(opencode_warning_count(&opencode_chat_transcript(&app)), 1);
    assert!(app.focused_chat().unwrap().semantic_transcript.is_empty());
    Ok(())
}

fn saved_opencode_approval(
    app: &TuiApp,
    session_id: Uuid,
    turn: usize,
) -> crate::harness_adapters::approval::Resolution {
    app.interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .and_then(|record| record.turns.get(turn))
        .and_then(|turn| turn.approval.clone())
        .expect("saved OpenCode turn approval")
}

#[tokio::test]
async fn opencode_writable_warning_once_across_modes_turns_and_reopen() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Plan, 0);
    app.composer.set_prompt("plan it".into());
    app.handle_key(enter, &tx, &logs)?;
    opencode_prompt_frame(&mut app, "plan it", 0);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let session_id = app.focused_chat().unwrap().session_id;
    let transcript = opencode_chat_transcript(&app);
    assert_eq!(opencode_warning_count(&transcript), 0);
    assert_eq!(
        saved_opencode_approval(&app, session_id, 0).sandbox,
        CodexSandboxMode::ReadOnly
    );

    app.set_chat_preset(InteractivePreset::Default);
    app.composer.set_prompt("writable one".into());
    app.handle_key(enter, &tx, &logs)?;
    opencode_prompt_frame(&mut app, "writable one", 1);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(opencode_warning_count(&transcript), 1);
    assert_ne!(
        saved_opencode_approval(&app, session_id, 1).sandbox,
        CodexSandboxMode::ReadOnly
    );

    app.composer.chat_approval = Some(ApprovalPolicy::Auto);
    app.composer.set_prompt("writable two".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(opencode_warning_count(&transcript), 1);
    assert_eq!(
        saved_opencode_approval(&app, session_id, 2).effective,
        ApprovalPolicy::Auto
    );

    drop(app);
    let mut reopened = test_app(root.clone());
    validate_restored_chat(&mut reopened).await;
    reopened.open_interactive_session_card(session_id);
    assert_eq!(reopened.focused_chat().unwrap().session_id, session_id);
    reopened.set_chat_preset(InteractivePreset::Default);
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(reopened.submit_focused_codex_session_turn(codex_launch_options("after reopen"), &tx,));
    opencode_prompt_frame(&mut reopened, "after reopen", 1);
    wait_for_chat_idle(&mut reopened, &mut rx, &tx).await;
    assert!(
        reopened.error_message.is_none(),
        "{:?}",
        reopened.error_message
    );
    assert_eq!(opencode_warning_count(&transcript), 1);
    assert_ne!(
        saved_opencode_approval(&reopened, session_id, 3).sandbox,
        CodexSandboxMode::ReadOnly
    );
    Ok(())
}

#[tokio::test]
async fn opencode_plan_cannot_borrow_codex_profile_trust() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
        "roles":{"plan":"planning"},
        "harness_profiles":{"planning":{"harness":"codex","approval_policy":"full_access"}}
    }"#,
    );
    let config = crate::harness_config::load_validated_forgra_config(&root)?;
    crate::codex_trust::trust_codex_config(&root, &config)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Plan, 0);
    app.composer.chat_approval = Some(ApprovalPolicy::AskUser);
    app.composer.opencode_approval = Some(ApprovalPolicy::AskUser);
    app.composer.set_prompt("plan it".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let session = app.focused_chat().unwrap().session_id;
    let approval = saved_opencode_approval(&app, session, 0);
    assert_eq!(approval.requested, ApprovalPolicy::FullAccess);
    assert_eq!(approval.effective, ApprovalPolicy::AskUser);
    assert!(approval.reason.unwrap().contains("OpenCode profile trust"));
    assert_eq!(approval.provider_setting, "forgra-readonly");
    assert_eq!(approval.sandbox, CodexSandboxMode::ReadOnly);
    assert!(!crate::opencode_trust::repo_is_trusted(&root));
    app.set_chat_preset(InteractivePreset::Default);
    app.composer.set_prompt("writable".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    assert!(render_to_text(&mut app, 140, 40).contains("OpenCode Repository Trust"));
    Ok(())
}

#[tokio::test]
async fn opencode_full_access_plan_does_not_consume_writable_warning() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"plan":"work","implement_medium":"work"},"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access"}}}"#,
    );
    let config = crate::harness_config::load_validated_forgra_config(&root)?;
    crate::opencode_trust::trust_opencode_config(&root, &config)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Plan, 0);
    app.composer.chat_approval = Some(ApprovalPolicy::FullAccess);
    // The fake requires the managed agent and checks each allow_once reply.
    app.composer.set_prompt("ASK_SHELL_73".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let session_id = app.focused_chat().unwrap().session_id;
    let transcript = opencode_chat_transcript(&app);
    assert_eq!(opencode_warning_count(&transcript), 0);
    let planned = saved_opencode_approval(&app, session_id, 0);
    assert_eq!(planned.effective, ApprovalPolicy::FullAccess);
    assert_eq!(planned.sandbox, CodexSandboxMode::ReadOnly);
    let mut record = app
        .interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .unwrap()
        .clone();
    record.turns[0].approval.as_mut().unwrap().sandbox = CodexSandboxMode::DangerFullAccess;
    assert!(!record.opencode_warning_emitted());
    let launch = record.turns[0].acp_launch.as_mut().unwrap();
    launch.preset = InteractivePreset::Review;
    launch.harness_options.approval_policy = Some(ApprovalPolicy::AskUser);
    assert!(!record.opencode_warning_emitted());
    record.turns[0]
        .acp_launch
        .as_mut()
        .unwrap()
        .harness_options
        .approval_policy = Some(ApprovalPolicy::FullAccess);
    assert!(record.opencode_warning_emitted());

    app.set_chat_preset(InteractivePreset::Default);
    app.composer.set_prompt("writable it".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(opencode_warning_count(&transcript), 1);
    let writable = saved_opencode_approval(&app, session_id, 1);
    assert_eq!(writable.effective, ApprovalPolicy::FullAccess);
    assert_eq!(writable.sandbox, CodexSandboxMode::DangerFullAccess);
    Ok(())
}

#[tokio::test]
async fn opencode_queued_writable_reply_skips_warning_and_records_approval() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    app.composer.set_prompt("WAIT_STEER".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_rendered(&mut app, &mut rx, &tx, "working").await;
    let session_id = app.focused_chat().unwrap().session_id;
    let transcript = opencode_chat_transcript(&app);
    assert_eq!(opencode_warning_count(&transcript), 1);
    app.composer.set_prompt("queued follow-up".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
        &tx,
        &logs,
    )?;
    assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);

    app.composer.set_prompt("finish first".into());
    app.handle_key(enter, &tx, &logs)?;
    // A new inherited policy must neither cancel nor elevate the queued reply.
    write_forgra_config(&root, CHAT_FULL);
    while !app.focused_chat().unwrap().queued_turns.is_empty() {
        let message = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(message, &tx);
    }
    opencode_prompt_frame(&mut app, "queued follow-up", 1);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(opencode_warning_count(&transcript), 1);
    let record = app
        .interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .unwrap();
    assert_eq!(record.turns.len(), 2);
    for turn in &record.turns {
        let approval = turn.approval.as_ref().unwrap();
        assert_eq!(approval.effective, ApprovalPolicy::AskUser);
        assert_ne!(approval.sandbox, CodexSandboxMode::ReadOnly);
    }
    Ok(())
}

#[tokio::test]
async fn opencode_stopped_writable_turn_consumes_warning() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Plan, 0);
    app.composer.set_prompt("plan it".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    let session_id = app.focused_chat().unwrap().session_id;
    let transcript = opencode_chat_transcript(&app);
    assert_eq!(opencode_warning_count(&transcript), 0);

    app.set_chat_preset(InteractivePreset::Default);
    app.composer.set_prompt("WAIT_STEER".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_rendered(&mut app, &mut rx, &tx, "working").await;
    assert_eq!(opencode_warning_count(&transcript), 1);
    let tab_id = app.active_pane_tab_id().unwrap();
    app.stop_codex_session_turn(tab_id);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert_ne!(
        saved_opencode_approval(&app, session_id, 1).sandbox,
        CodexSandboxMode::ReadOnly
    );

    app.composer.set_prompt("retry writable".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(opencode_warning_count(&transcript), 1);
    assert_ne!(
        saved_opencode_approval(&app, session_id, 2).sandbox,
        CodexSandboxMode::ReadOnly
    );
    Ok(())
}

#[tokio::test]
async fn opencode_agent_change_keeps_warning_and_fresh_clear_reset_it() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    app.composer.set_prompt("first".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let original = app.focused_chat().unwrap().session_id;
    let original_transcript = opencode_chat_transcript(&app);
    assert_eq!(opencode_warning_count(&original_transcript), 1);

    app.composer.active_target_config_mut().agent_selection =
        AgentSelection::Explicit("plan".into());
    app.composer.set_prompt("agent change".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(opencode_warning_count(&original_transcript), 1);
    assert_eq!(
        saved_opencode_approval(&app, original, 1).provider_setting,
        "plan"
    );

    app.composer.set_prompt("/fresh replacement".into());
    app.handle_key(enter, &tx, &logs)?;
    opencode_prompt_frame(&mut app, "replacement", 1);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let fresh = app.focused_chat().unwrap().session_id;
    assert_ne!(fresh, original);
    let fresh_transcript = opencode_chat_transcript(&app);
    assert_ne!(fresh_transcript, original_transcript);
    assert_eq!(opencode_warning_count(&fresh_transcript), 1);
    assert_eq!(opencode_warning_count(&original_transcript), 1);

    app.composer.chat_approval = Some(ApprovalPolicy::AskUser);
    app.composer.opencode_approval = Some(ApprovalPolicy::FullAccess);
    app.composer.set_prompt("/clear".into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.focused_chat().unwrap().is_draft);
    assert_eq!(app.composer.chat_approval, Some(ApprovalPolicy::AskUser));
    assert_eq!(app.composer.opencode_approval, None);
    app.composer.set_prompt("after clear".into());
    app.handle_key(enter, &tx, &logs)?;
    opencode_prompt_frame(&mut app, "after clear", 1);
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let cleared = app.focused_chat().unwrap().session_id;
    assert_ne!(cleared, fresh);
    let cleared_transcript = opencode_chat_transcript(&app);
    assert_ne!(cleared_transcript, fresh_transcript);
    assert_eq!(opencode_warning_count(&cleared_transcript), 1);
    assert_eq!(opencode_warning_count(&fresh_transcript), 1);
    Ok(())
}

#[tokio::test]
async fn opencode_fork_receives_its_own_warning_once() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    crate::opencode_trust::trust_opencode_repository_only(&root)?;
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    app.composer.set_prompt("original".into());
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let parent = app.focused_chat().unwrap().session_id;
    let parent_transcript = opencode_chat_transcript(&app);
    assert_eq!(opencode_warning_count(&parent_transcript), 1);

    app.fork_chat(&tx)?;
    tokio::time::timeout(Duration::from_secs(12), async {
        while app.opencode_fork.is_some() {
            let message = rx.recv().await.expect("TUI message channel closed");
            app.handle_tui_message_with_sender(message, &tx);
        }
    })
    .await
    .unwrap();
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let child = app.focused_chat().unwrap().session_id;
    assert_ne!(child, parent);
    let child_transcript = opencode_chat_transcript(&app);
    assert_eq!(opencode_warning_count(&child_transcript), 1);

    assert!(app.submit_focused_codex_session_turn(codex_launch_options("forked"), &tx));
    // The parent's warning is inside the collapsed fork history.
    opencode_prompt_frame(&mut app, "forked", 1);
    assert!(capture_tui_state(&app).tabs.iter().any(|tab| {
        matches!(tab.kind, WorkspaceTabKindState::Chat { session_id } if session_id == child)
    }));
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(opencode_warning_count(&child_transcript), 2);
    assert_eq!(opencode_warning_count(&parent_transcript), 1);
    assert_ne!(
        saved_opencode_approval(&app, child, 0).sandbox,
        CodexSandboxMode::ReadOnly
    );
    Ok(())
}

#[test]
fn opencode_chat_first_use_mouse_and_forget() -> anyhow::Result<()> {
    for fail_save in [false, true] {
        let (_temp, root) = temp_git_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let enter = key(KeyCode::Enter);
        app.composer.set_prompt("send once".into());
        app.handle_key(enter, &tx, &logs)?;
        {
            let _guard = super::super::guarded_fs::forbid_io();
            app.handle_key(enter, &tx, &logs)?;
            assert!(render_to_text(&mut app, 60, 10).contains("Resize to confirm"));
            app.handle_key(key(KeyCode::Down), &tx, &logs)?;
            app.handle_key(enter, &tx, &logs)?;
        }
        let text = render_to_text(&mut app, 160, 40);
        let (y, row) = text
            .lines()
            .enumerate()
            .find(|(_, s)| s.contains("Trust Repository & Send with Full Access"))
            .unwrap();
        let x = row.chars().take_while(|c| *c != '&').count();
        let click = mouse(MouseEventKind::Down(MouseButton::Left), x as u16, y as u16);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            app.handle_key(key(KeyCode::BackTab), &tx, &logs)?;
            super::super::runtime::handle_terminal_event(
                &mut app,
                &tx,
                &logs,
                Event::Resize(42, 58),
            )?;
            app.handle_mouse_event_with_channels(click, &tx, &logs)?;
            app.handle_key(enter, &tx, &logs)?;
            let wrapped = render_to_text(&mut app, 42, 58);
            assert!(wrapped.contains("› Cancel"), "{wrapped}");
            render_to_text(&mut app, 160, 40);
        }
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), x as u16, y as u16),
            &tx,
            &logs,
        )?;
        assert_eq!(
            app.captured_chat_launches.as_ref().unwrap().len(),
            1,
            "{:?}",
            app.error_message
        );
        assert_eq!(
            app.interactive_sessions[0].opencode_approval,
            Some(ApprovalPolicy::FullAccess)
        );
        let scope =
            || crate::opencode_trust::chat::Scope::load(&root, HarnessRole::ImplementMedium, None);
        assert!(scope()?.authorized());
        assert!(!scope()?.profile.trusted());
        let tab = app.active_pane_tab_id().unwrap();
        app.handle_codex_session_event(tab, CodexSessionEvent::PromptSent);
        app.codex_session_tab_mut_by_id(tab).unwrap().status = CodexSessionStatus::Idle;
        app.composer.set_prompt("/approval".into());
        app.handle_key(enter, &tx, &logs)?;
        app.handle_composer_popover_key(key(KeyCode::Down));
        app.handle_composer_popover_key(enter);
        assert!(render_to_text(&mut app, 160, 40).contains("Forget OpenCode Full Access"));
        let metadata = interactive_session_metadata_path(&root, app.interactive_sessions[0].id);
        let _guard = crate::artifacts::set_before_persist_fault_hook(move |path| {
            anyhow::ensure!(
                !fail_save || path != metadata.as_std_path(),
                "injected session failure"
            );
            Ok(())
        });
        app.handle_key(key(KeyCode::Down), &tx, &logs)?;
        app.handle_key(enter, &tx, &logs)?;
        assert_eq!(
            app.composer.opencode_approval,
            Some(ApprovalPolicy::AskUser)
        );
        if fail_save {
            assert!(
                app.error_message
                    .as_deref()
                    .is_some_and(|e| e.contains("injected session failure")),
                "{:?}",
                app.error_message
            );
        } else {
            assert_eq!(
                app.interactive_sessions[0].opencode_approval,
                Some(ApprovalPolicy::AskUser)
            );
        }
        assert!(!scope()?.authorized());
        assert!(scope()?.repository);
    }
    Ok(())
}

#[test]
fn opencode_chat_first_use_regular_policies() -> anyhow::Result<()> {
    use ApprovalPolicy::*;
    for policy in [AskUser, Auto, ProviderAuto, FullAccess] {
        let (_temp, root) = temp_git_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
        app.composer.chat_approval = Some(policy);
        app.composer.set_prompt("original".into());
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        for stale in [true, false] {
            app.handle_key(enter, &tx, &logs)?;
            let text = render_to_text(&mut app, 150, 40);
            assert!(text.contains("Trust Repository & Send with"));
            app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)?;
            if stale {
                app.composer.set_prompt("edited".into());
            }
            app.handle_key(enter, &tx, &logs)?;
            assert_eq!(crate::opencode_trust::repo_is_trusted(&root), !stale);
        }
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 1);
        assert_eq!(
            launches[0].harness_options.approval_policy,
            Some(if policy == FullAccess {
                AskUser
            } else {
                policy
            })
        );
        assert!(!crate::opencode_trust::launch_trust_for_repo(&root).full_access);
    }
    Ok(())
}

#[tokio::test]
async fn opencode_chat_confirmed_override_survives_restart() -> anyhow::Result<()> {
    let _shim = crate::harness_adapters::opencode_acp_shim();
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("first".into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(render_to_text(&mut app, 120, 32).contains("OpenCode Repository Trust"));
    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        &tx,
        &logs,
    )?;
    app.handle_key(enter, &tx, &logs)?;
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let id = app.focused_chat().unwrap().session_id;
    assert!(!crate::opencode_trust::launch_trust_for_repo(&root).full_access);
    drop(app);
    let mut app = test_app(root.clone());
    validate_restored_chat(&mut app).await;
    app.open_interactive_session_card(id);
    assert_eq!(
        app.composer.opencode_approval,
        Some(ApprovalPolicy::FullAccess)
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("second".into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert!(app.opencode_view.is_none());
    wait_for_chat_idle(&mut app, &mut rx, &tx).await;
    assert_eq!(
        app.interactive_sessions
            .iter()
            .find(|r| r.id == id)
            .unwrap()
            .turns
            .len(),
        2
    );
    assert_eq!(
        saved_opencode_approval(&app, id, 1).effective,
        ApprovalPolicy::FullAccess
    );
    assert!(render_to_text(&mut app, 140, 38).contains("OpenCode chat reply"));
    Ok(())
}

#[test]
fn opencode_fresh_rejects_same_size_image_change_during_consent() -> anyhow::Result<()> {
    let (_temp, root) = writable_chat_root(InteractiveHarness::OpenCode);
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 4))?;
    app.handle_key(enter, &tx, &logs)?;
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
    app.composer.chat_approval = Some(ApprovalPolicy::FullAccess);
    app.composer.set_prompt("/fresh".into());
    app.handle_key(enter, &tx, &logs)?;
    assert!(render_to_text(&mut app, 160, 40).contains("Trust Full Access"));
    let image = &app.interactive_sessions[0]
        .last_replay()
        .unwrap()
        .image_attachments[0];
    let mut bytes = fs::read(&image.path)?;
    bytes[0] ^= 1;
    fs::write(&image.path, bytes)?;
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)?;
    app.handle_key(enter, &tx, &logs)?;
    assert!(app.error_message.unwrap().contains("changed"));
    assert_eq!(app.composer.prompt, "/fresh");
    assert_eq!(app.captured_chat_launches.unwrap().len(), 1);
    assert!(
        !crate::opencode_trust::chat::Scope::load(&root, HarnessRole::ImplementMedium, None)?
            .authorized()
    );
    Ok(())
}

#[test]
fn opencode_chat_plan_rejects_changed_ask_origin() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs, id) = open_test_plan_for(root.clone(), InteractiveHarness::OpenCode);
    app.codex_session_tab_mut_by_id(id).unwrap().ask = Some(super::super::AskKey {
        task: Uuid::new_v4(),
        sequence: 0,
    });
    plan_number_key(&mut app, &tx, '2');
    if let Some(pending) = app.pending_plan_choice.clone() {
        app.service_pending_plan_choice(pending.deadline, &tx)?;
    }
    assert!(render_to_text(&mut app, 150, 40).contains("OpenCode Repository Trust"));
    app.codex_session_tab_mut_by_id(id)
        .unwrap()
        .ask
        .as_mut()
        .unwrap()
        .sequence += 1;
    for code in [KeyCode::Down, KeyCode::Enter] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)?;
    }
    assert!(
        app.codex_session_tab_ref_by_id(id)
            .unwrap()
            .proposal
            .is_some()
    );
    assert!(app.error_message.unwrap().contains("changed"));
    assert!(app.captured_chat_launches.unwrap().is_empty());
    assert!(!crate::opencode_trust::repo_is_trusted(&root));
    Ok(())
}

#[test]
fn opencode_chat_override_is_local_and_use_profile_clears_it() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let open = InteractiveHarness::OpenCode;
    let preset = InteractivePreset::Default;
    app.open_chat_draft(open, preset, 0);
    app.composer.chat_approval = Some(ApprovalPolicy::Auto);
    app.composer.opencode_approval = Some(ApprovalPolicy::FullAccess);
    for harness in InteractiveHarness::all() {
        let expected = if harness == open {
            ApprovalPolicy::FullAccess
        } else {
            ApprovalPolicy::Auto
        };
        assert_eq!(
            app.interactive_harness_options(harness, preset)
                .approval_policy,
            Some(expected)
        );
    }
    app.composer.set_prompt("/approval".into());
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_key(key(KeyCode::Enter), &tx, &logs)?;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        // Move from Full Access to Use profile.
        for _ in 0..4 {
            app.handle_composer_popover_key(key(KeyCode::Up));
        }
    }
    app.handle_composer_popover_key(key(KeyCode::Enter));
    assert_eq!(app.composer.chat_approval, None);
    assert_eq!(app.composer.opencode_approval, None);
    assert_eq!(
        app.interactive_harness_options(open, preset)
            .approval_policy,
        Some(ApprovalPolicy::AskUser)
    );
    Ok(())
}
