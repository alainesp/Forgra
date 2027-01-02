use super::*;

#[test]
fn indexed_transcript_ask_final_part_uses_lookback_and_preserves_fallback() {
    let (_temp, root) = temp_root();
    let answer = "a".repeat(128 * 1024);
    let (id, dir) = write_completed_ask_task(&root, "ask", "Original", &answer);
    fs::write(dir.join("01-ask/output.md"), format!("{answer}\r\n")).unwrap();
    let path = dir.join("01-ask/transcript.md");
    fs::write(&path, encoded_transcript(&TranscriptEvent::agent(&answer))).unwrap();
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let record = app.focused_ask().unwrap().load(&root).unwrap().unwrap();
    let other = "b".repeat(answer.len());
    for (body, tail, fallback) in [(&answer, "\n", false), (&other, "a", true)] {
        let text = format!("{body}{tail}");
        fs::write(&path, encoded_transcript(&TranscriptEvent::agent(text))).unwrap();
        let (_, source) =
            crate::tui::ask_chat::indexed_ask_history(&root, &record, &Default::default(), false)
                .unwrap();
        assert_eq!(source.events[0].body(), tail);
        assert_eq!(source.events.len(), 1 + usize::from(fallback));
        if fallback {
            assert_eq!(source.events[1].body().trim(), answer);
        }
    }
}

#[test]
fn image_history_ask_replay_keeps_trailing_receipt_after_the_answer() {
    let (_temp, root) = temp_root();
    let text = "Chart ![disk](plot.png)";
    let (id, dir) = write_completed_ask_task(&root, "ask", "Question", text);
    let receipt =
        TranscriptEvent::tool_output(Some(crate::tui::image_history::METHOD.into()), None, "")
            .with_item_id(Some(uuid::Uuid::new_v4().to_string()));
    let events = [TranscriptEvent::agent(text), receipt.clone()];
    fs::write(
        dir.join("01-ask/transcript.md"),
        events.iter().map(encoded_transcript).collect::<String>(),
    )
    .unwrap();
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let record = app.focused_ask().unwrap().load(&root).unwrap().unwrap();
    let (_, source) =
        crate::tui::ask_chat::indexed_ask_history(&root, &record, &Default::default(), false)
            .unwrap();
    assert_eq!(source.events.last(), Some(&receipt));
    assert_eq!(source.events[source.events.len() - 2].body(), text);
}

#[test]
fn continue_ask_opens_default_with_settings_chat_approval() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let tab = app.focused_chat().expect("focused Ask tab");
    assert_eq!(tab.title, "Ask");
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    assert_eq!(app.composer.chat_approval, None);
    assert!(app.chat_approval_available());
    let mut options = codex_launch_options("follow up");
    options.capture_permissions(&root, InteractiveHarness::Codex, &app.composer)?;
    let (approval, read_only) = options.turn_approval();
    assert!(!read_only);
    assert_eq!(approval.requested, ApprovalPolicy::Auto);

    let (app_tx, log_tx) = test_channels();
    app.composer.set_prompt("/approval".into());
    assert!(
        app.composer_slash_command_matches()
            .iter()
            .any(|command| command.name == "/approval")
    );

    app.composer.set_prompt("/plan".into());
    app.submit_slash_command(&app_tx, &log_tx)?;
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert!(!app.chat_approval_available());
    app.composer.set_prompt("/clear".into());
    app.submit_slash_command(&app_tx, &log_tx)?;
    assert!(
        app.error_message
            .as_deref()
            .unwrap_or_default()
            .contains("Command unavailable in Ask chats")
    );
    app.composer.set_prompt("/default".into());
    app.submit_slash_command(&app_tx, &log_tx)?;
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    Ok(())
}

#[test]
fn legacy_read_only_ask_settings_upgrade_to_chat_approval() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root)?.unwrap();
    record.composer_settings = Some((
        InteractivePreset::Default,
        HarnessOptions {
            approval_policy: Some(ApprovalPolicy::Auto),
            codex_sandbox: Some(CodexSandboxMode::ReadOnly),
            ..Default::default()
        },
    ));
    save_interactive_session(&root, &record)?;
    drop(app);

    let mut app = test_app(root.clone());
    app.continue_ask(id);
    assert_eq!(app.composer.chat_approval, None);
    let mut options = codex_launch_options("follow up");
    options.capture_permissions(&root, InteractiveHarness::Codex, &app.composer)?;
    let (approval, read_only) = options.turn_approval();
    assert!(!read_only);
    assert_eq!(approval.requested, ApprovalPolicy::FullAccess);
    Ok(())
}

fn set_ask_invocation(
    root: &Utf8Path,
    task_id: uuid::Uuid,
    harness: HarnessKind,
    model: Option<&str>,
    effort: Option<&str>,
    speed: Option<&str>,
) -> anyhow::Result<()> {
    let store = ArtifactStore::open(root, task_id)?;
    let mut metadata = store.read_metadata()?;
    let now = time::OffsetDateTime::now_utc();
    let step = metadata.steps.first_mut().expect("ask step");
    step.harness = Some(harness);
    step.latest_harness_invocation = Some(crate::artifacts::StepHarnessInvocationSummary {
        step_id: "ask".into(),
        invocation_index: 1,
        attempt: 1,
        harness,
        role: Some(HarnessRole::WorkflowAsk),
        mode: StepMode::ReadOnly,
        status: crate::artifacts::HarnessInvocationStatus::Completed,
        requested_model: model.map(str::to_owned),
        requested_effort: effort.map(str::to_owned),
        requested_service_tier: speed.map(str::to_owned),
        actual_model: model.map(str::to_owned),
        actual_effort: effort.map(str::to_owned),
        actual_service_tier: speed.map(str::to_owned),
        actual_provider: None,
        actual_thread_id: Some("thread-orig".into()),
        actual_turn_id: Some("turn-orig".into()),
        actual_codex_process_key: None,
        actual_codex_process_cwd: None,
        actual_codex_process_pid: None,
        actual_codex_pool_instance_id: None,
        started_at: now,
        completed_at: Some(now),
        usage: Default::default(),
        request_usage: Vec::new(),
    });
    metadata.acp_backed |= harness.requires_acp_marker();
    metadata.claude_acp_backed |= harness.real_kind() == HarnessKind::Claude;
    write_json(task_metadata_path(store.root()), &metadata)?;
    Ok(())
}

#[test]
fn fix_investigation_continue_opens_default_with_inherited_settings_and_chat_approval()
-> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let (source, _) = write_step_error_task(
        &root,
        "test",
        TaskStatus::Failed,
        &[("implement", Some("failed"))],
    );
    let source_meta = ArtifactStore::open(&root, source)?.read_metadata()?;
    let origin = crate::diagnostic::Origin::workflow(&source_meta).unwrap();
    let fix_id = crate::task_runner::fix::local_attempt(
        &root,
        WorkflowInput {
            user_prompt: "Investigate".into(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        &TaskOptions::for_diagnostic(origin),
        &anyhow::anyhow!("Explain unavailable"),
    )?
    .task_id;
    let store = ArtifactStore::open(&root, fix_id)?;
    let mut metadata = store.read_metadata()?;
    metadata.status = TaskStatus::Completed;
    metadata.steps[0].status = StepStatus::Completed;
    metadata.steps[0].attempts = 1;
    metadata.steps[0].artifact = Some("01-ask/output.md".into());
    record_test_step_executions(&mut metadata);
    write_json(task_metadata_path(store.root()), &metadata)?;
    store.write_markdown_artifact("ask", "Diagnostic root cause")?;
    set_ask_invocation(
        &root,
        fix_id,
        HarnessKind::Codex,
        Some("gpt-5.4"),
        Some("high"),
        Some("fast"),
    )?;

    let mut app = test_app(root.clone());
    app.continue_ask(fix_id);
    assert_eq!(app.error_message, None);
    let tab = app.focused_chat().expect("focused Ask tab");
    assert_eq!(tab.title, "Ask");
    assert_eq!(tab.ask_role, HarnessRole::Explain);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    assert_eq!(app.composer.chat_approval, None);
    let target = app.composer.active_target_config();
    assert_eq!(target.model.as_deref(), Some("gpt-5.4"));
    assert_eq!(target.effort.as_deref(), Some("high"));
    assert_eq!(
        target.codex_service_tier,
        Some(CodexServiceTierOverride::Fast)
    );

    let mut options = codex_launch_options("apply the fix");
    options.capture_permissions(&root, InteractiveHarness::Codex, &app.composer)?;
    let (approval, read_only) = options.turn_approval();
    assert!(!read_only);
    assert_eq!(approval.requested, ApprovalPolicy::Auto);
    Ok(())
}

#[test]
fn ask_approval_pin_persists_across_tab_switches_and_restarts() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let mut app = test_app(root.clone());
    let dashboard = app.active_pane_tab_id().unwrap();
    app.continue_ask(id);
    let ask_tab = app.active_pane_tab_id().unwrap();
    assert_eq!(app.composer.chat_approval, None);

    // Pin Auto via /approval picker (index 1 = Auto).
    app.choose_chat_approval(1);
    assert_eq!(app.composer.chat_approval, Some(ApprovalPolicy::Auto));

    // Survives tab switch.
    app.activate_tab_by_id(dashboard);
    app.activate_tab_by_id(ask_tab);
    assert_eq!(app.composer.chat_approval, Some(ApprovalPolicy::Auto));
    drop(app);

    // Survives TUI restart even while Settings remains FullAccess.
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    assert_eq!(app.composer.chat_approval, Some(ApprovalPolicy::Auto));
    let mut options = codex_launch_options("follow up");
    options.capture_permissions(&root, InteractiveHarness::Codex, &app.composer)?;
    assert_eq!(options.turn_approval().0.requested, ApprovalPolicy::Auto);

    // Selecting "Use chat default" clears the pin and persists unpinned.
    app.choose_chat_approval(0);
    assert_eq!(app.composer.chat_approval, None);
    drop(app);

    let mut app = test_app(root.clone());
    app.continue_ask(id);
    assert_eq!(app.composer.chat_approval, None);
    let mut options = codex_launch_options("follow up");
    options.capture_permissions(&root, InteractiveHarness::Codex, &app.composer)?;
    assert_eq!(
        options.turn_approval().0.requested,
        ApprovalPolicy::FullAccess
    );
    Ok(())
}

#[test]
fn ask_repaint_and_typing_perform_zero_ui_thread_io_cold_and_warm() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.continue_ask(id);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    // Cold path: idle Ask preview renders loading state and accepts typing without disk I/O.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let header = composer_header_line_text(&mut app, 220, 35);
        assert!(header.contains("Loading approvals"), "{header}");
        assert!(!header.contains("Read-Only"), "{header}");
        for ch in ['h', 'e', 'l', 'l', 'o'] {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &tx,
                &logs,
            )?;
        }
        assert_eq!(app.composer.prompt, "hello");
    }

    // Warm path: cached preview renders effective policy and records displayed permissions without I/O.
    app.seed_permission_preview(InteractiveHarness::Codex, InteractivePreset::Default);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let header = composer_header_line_text(&mut app, 220, 35);
        assert!(header.contains("Auto"), "{header}");
        assert!(!header.contains("Read-Only"), "{header}");
        assert!(app.composer.displayed_permissions.is_some());
        app.handle_key(
            KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        assert_eq!(app.composer.prompt, "hello!");
    }

    // Changing Settings after the preview was painted triggers pre-launch reconciliation.
    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );
    let mut options = codex_launch_options("hello!");
    options.capture_permissions(&root, InteractiveHarness::Codex, &app.composer)?;
    let err = app
        .reconcile_permissions(&root, &options, None)
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("Permissions changed"),
        "{err:#}"
    );
    Ok(())
}

#[test]
fn ask_slash_commands_and_skills_respect_provider_and_reserved_boundaries() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (app_tx, log_tx) = test_channels();

    // 1) Claude Ask: skills in Default only, advertised reserved commands blocked, /custom allowed.
    let (claude_id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    set_ask_invocation(&root, claude_id, HarnessKind::Claude, None, None, None)?;
    let mut app = test_app(root.clone());
    app.cached_skill_names = vec!["my-skill".into(), "clear".into()];
    app.cached_claude_skills = vec!["claude-skill".into(), "clear".into()];
    app.continue_ask(claude_id);
    if let Some(tab) = app
        .active_pane_tab_id()
        .and_then(|id| app.codex_session_tab_mut_by_id(id))
    {
        tab.acp_settings = Some(crate::acp::Session {
            provider: Some(HarnessKind::Claude),
            copilot: None,
            session_id: "claude-s1".into(),
            cwd: root.clone(),
            last_session_usd: None,
            opencode_context: None,
            images: Some(true),
            commands: json!([
                {"name": "compact", "description": "Compact"},
                {"name": "clear", "description": "Clear"},
                {"name": "fork", "description": "Fork"},
                {"name": "review", "description": "Review"},
                {"name": "fresh", "description": "Provider fresh"},
                {"name": "custom", "description": "Custom cmd"}
            ]),
            config: serde_json::Value::Null,
            completed_compaction_ids: Default::default(),
            writable_agent: None,
        });
    }
    app.composer.set_prompt("/".into());
    let names: Vec<String> = app
        .composer_slash_command_matches()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert!(names.contains(&"/approval".into()), "{names:?}");
    assert!(names.contains(&"/claude-skill".into()), "{names:?}");
    assert!(names.contains(&"/attach".into()), "{names:?}");
    assert!(names.contains(&"/provider".into()), "{names:?}");
    assert!(names.contains(&"/custom".into()), "{names:?}");
    assert_eq!(names.iter().filter(|n| n.as_str() == "/fresh").count(), 1);
    for forbidden in ["/compact", "/clear", "/fork", "/review"] {
        assert!(
            !names.contains(&forbidden.into()),
            "unexpected {forbidden} in {names:?}"
        );
        app.error_message = None;
        app.composer.set_prompt(forbidden.into());
        app.submit_slash_command(&app_tx, &log_tx)?;
        assert_eq!(
            app.error_message.as_deref(),
            Some("Command unavailable in Ask chats"),
            "failed rejecting {forbidden}"
        );
    }
    // Typing /review in Ask must not switch header preview to Review mode.
    app.composer.set_prompt("/review".into());
    let header = composer_header_line_text(&mut app, 220, 35);
    assert!(!header.contains("Review"), "{header}");

    // Switching to /plan hides Claude skills and disables /approval.
    app.composer.set_prompt("/plan".into());
    app.submit_slash_command(&app_tx, &log_tx)?;
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    app.composer.set_prompt("/claude-skill".into());
    assert!(app.composer_slash_command_matches().is_empty());
    assert!(!app.chat_approval_available());
    drop(app);

    // 2) Copilot Ask: skills in Default only; advertised ACP commands are not suggested.
    let (copilot_id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    set_ask_invocation(&root, copilot_id, HarnessKind::Copilot, None, None, None)?;
    let mut app = test_app(root.clone());
    app.cached_skill_names = vec!["copilot-skill".into()];
    app.continue_ask(copilot_id);
    if let Some(tab) = app
        .active_pane_tab_id()
        .and_then(|id| app.codex_session_tab_mut_by_id(id))
    {
        tab.acp_settings = Some(crate::acp::Session {
            provider: Some(HarnessKind::Copilot),
            copilot: None,
            session_id: "cop-s1".into(),
            cwd: root.clone(),
            last_session_usd: None,
            opencode_context: None,
            images: Some(false),
            commands: json!([{"name": "custom", "description": "Custom"}]),
            config: serde_json::Value::Null,
            completed_compaction_ids: Default::default(),
            writable_agent: None,
        });
    }
    app.composer.set_prompt("/".into());
    let names: Vec<String> = app
        .composer_slash_command_matches()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert!(names.contains(&"/copilot-skill".into()), "{names:?}");
    assert!(!names.contains(&"/custom".into()), "{names:?}");
    app.composer.set_prompt("/plan".into());
    app.submit_slash_command(&app_tx, &log_tx)?;
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    app.composer.set_prompt("/copilot-skill".into());
    assert!(app.composer_slash_command_matches().is_empty());
    drop(app);

    // 3) OpenCode Ask: /agent persists agent_selection, Inherit uses ImplementMedium profile,
    // and opencode_warning_emitted tracks writable Ask turns.
    write_forgra_config(
        &root,
        r#"{
            "roles": {"implement_medium": "oc"},
            "harness_profiles": {
                "oc": {"harness": "opencode", "opencode_agent": "build"}
            }
        }"#,
    );
    let (oc_id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    set_ask_invocation(&root, oc_id, HarnessKind::OpenCode, None, None, None)?;
    let mut app = test_app(root.clone());
    app.continue_ask(oc_id);
    app.composer.set_prompt("/".into());
    let names: Vec<String> = app
        .composer_slash_command_matches()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert!(names.contains(&"/agent".into()), "{names:?}");
    assert!(names.contains(&"/provider".into()), "{names:?}");
    assert!(names.contains(&"/attach".into()), "{names:?}");
    assert!(!names.contains(&"/fork".into()), "{names:?}");
    assert!(!names.contains(&"/fresh".into()), "{names:?}");

    let mut options = codex_launch_options("edit");
    options.capture_permissions(&root, InteractiveHarness::OpenCode, &app.composer)?;
    assert_eq!(
        options.harness_options.opencode_agent.as_deref(),
        Some("build")
    );

    app.composer.active_target_config_mut().agent_selection =
        AgentSelection::Explicit("custom-agent".into());
    app.persist_composer_config();
    drop(app);
    let mut app = test_app(root.clone());
    app.continue_ask(oc_id);
    assert_eq!(
        app.composer.active_target_config().agent_selection,
        AgentSelection::Explicit("custom-agent".into())
    );
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root)?.unwrap();
    assert!(!record.opencode_warning_emitted());
    record.push_pending_turn(None, None);
    let turn = record.turns.last_mut().unwrap();
    turn.approval = Some(crate::harness_adapters::approval::Resolution::resolve(
        &HarnessOptions {
            approval_policy: Some(ApprovalPolicy::Auto),
            ..Default::default()
        },
        CodexSandboxMode::WorkspaceWrite,
        true,
    ));
    assert!(record.opencode_warning_emitted());
    Ok(())
}

#[test]
fn codex_ask_params_and_saved_command_projection_follow_mode_and_full_access() -> anyhow::Result<()>
{
    let (_tmp, root) = temp_git_root();
    write_tui_config(
        &root,
        r#"{"chats":{"default_mode_approval":"full_access"}}"#,
    );
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let mut app = test_app(root.clone());
    app.continue_ask(id);

    // Default mode with FullAccess -> dangerFullAccess.
    let mut default_opts = codex_launch_options("edit");
    default_opts.capture_permissions(&root, InteractiveHarness::Codex, &app.composer)?;
    let (approval, read_only) = default_opts.turn_approval();
    assert!(!read_only);
    assert_eq!(
        codex_session_thread_start_params(&root, &default_opts, &approval)["sandbox"],
        "danger-full-access"
    );
    assert_eq!(
        codex_session_turn_start_params(&root, &default_opts, "thread-1", &approval)?["sandboxPolicy"]
            ["type"],
        "dangerFullAccess"
    );

    // Plan mode -> readOnly.
    app.composer.interactive_preset = InteractivePreset::Plan;
    let mut plan_opts = codex_launch_options("plan");
    plan_opts.preset = InteractivePreset::Plan;
    plan_opts.capture_permissions(&root, InteractiveHarness::Codex, &app.composer)?;
    let (plan_approval, plan_read_only) = plan_opts.turn_approval();
    assert!(plan_read_only);
    assert_eq!(
        codex_session_turn_start_params(&root, &plan_opts, "thread-1", &plan_approval)?["sandboxPolicy"]
            ["type"],
        "readOnly"
    );

    // Saved Full Access Codex Ask command approval is projected on Ask replay.
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root)?.unwrap();
    let turn_index = record.push_pending_turn(Some("gpt-5.4".into()), None);
    record.turns[0].status = InteractiveSessionTurnStatus::Completed;
    record.turns[0].turn_generation = Some(1);
    record.turns[0]
        .request_usage
        .push(crate::artifacts::RequestUsageRecord {
            thread_id: Some("thread-1".into()),
            turn_id: Some("turn-1".into()),
            ..Default::default()
        });
    default_opts.native_thread = Some("thread-1".into());
    record
        .ask
        .as_mut()
        .unwrap()
        .launches
        .insert(turn_index, default_opts);
    let approval_event = TranscriptEvent::ToolCall {
        method: "item/commandExecution/requestApproval".into(),
        name: None,
        command: Some("cargo check".into()),
        item_id: Some("cmd-1".into()),
        status: None,
        body: String::new(),
        params: json!({"threadId": "thread-1", "turnId": "turn-1"}),
    };
    let turn_md = key.dir(&root).join(format!("turn-{turn_index}.md"));
    fs::create_dir_all(turn_md.parent().unwrap())?;
    fs::write(&turn_md, encoded_transcript(&approval_event))?;
    save_interactive_session(&root, &record)?;

    let (_, source) =
        crate::tui::ask_chat::indexed_ask_history(&root, &record, &Default::default(), false)?;
    assert!(
        source.events.iter().any(|event| matches!(
            event,
            TranscriptEvent::ToolOutput {
                method: Some(method),
                command: Some(cmd),
                ..
            } if method == "item/commandExecution/approved" && cmd == "cargo check"
        )),
        "expected projected approved command in Ask replay: {:?}",
        source.events
    );
    Ok(())
}

#[test]
fn ask_plan_proposal_implements_in_place_and_clear_session_reattaches() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    write_tui_config(&root, r#"{"chats":{"default_mode_approval":"auto"}}"#);
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    set_ask_invocation(
        &root,
        id,
        HarnessKind::Codex,
        Some("gpt-5.4"),
        Some("high"),
        None,
    )?;
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.continue_ask(id);
    let ask_tab_id = app.active_pane_tab_id().unwrap();
    let ask_key = app.focused_ask().unwrap();

    // Switch to Plan mode and attach a Plan proposal.
    app.composer.set_prompt("/plan".into());
    app.submit_slash_command(&tx, &logs)?;
    let generation = app.focused_chat().unwrap().turn_generation;
    if let Some(tab) = app.codex_session_tab_mut_by_id(ask_tab_id) {
        tab.proposal = Some(crate::tui::shell::PlanProposal::new(
            generation,
            "# Plan\n\n1. Apply change".into(),
        ));
    }

    // With unsent draft input (blocked), prepare_plan must not pop up the dialog.
    app.composer.set_prompt("unsent draft".into());
    app.prepare_plan();
    assert!(!app.plan_visible());
    app.composer.clear_prompt();

    // Below 40% context -> defaults to ImplementCurrent; at >= 40% -> ImplementClear.
    if let Some(tab) = app.codex_session_tab_mut_by_id(ask_tab_id) {
        tab.progress.context = Some(crate::agent_progress::Context {
            used: 20,
            capacity: Some(100),
        });
    }
    app.prepare_plan();
    assert_eq!(
        app.focused_chat()
            .unwrap()
            .proposal
            .as_ref()
            .and_then(|p| p.dialog.as_ref())
            .map(|d| d.selected),
        Some(PlanChoice::ImplementCurrent)
    );
    if let Some(tab) = app.codex_session_tab_mut_by_id(ask_tab_id) {
        tab.progress.context = Some(crate::agent_progress::Context {
            used: 45,
            capacity: Some(100),
        });
        if let Some(plan) = tab.proposal.as_mut() {
            plan.shown = false;
            plan.dialog = None;
        }
    }
    app.prepare_plan();
    assert_eq!(
        app.focused_chat()
            .unwrap()
            .proposal
            .as_ref()
            .and_then(|p| p.dialog.as_ref())
            .map(|d| d.selected),
        Some(PlanChoice::ImplementClear)
    );

    // Confirm ImplementCurrent: executes directly in the Ask tab in Default mode,
    // sets implement_from_plan = true, and preserves Ask model/effort/(role default) speed.
    app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx, &logs)?;
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )?;
    assert_eq!(app.error_message, None);
    assert_eq!(app.active_pane_tab_id(), Some(ask_tab_id));
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    assert_eq!(
        app.composer.active_target_config().codex_service_tier,
        None,
        "in-place Ask implementation should preserve (role default) speed"
    );
    let launches = app.captured_chat_launches.as_ref().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].preset, InteractivePreset::Default);
    assert_eq!(
        launches[0].harness_options.model.as_deref(),
        Some("gpt-5.4")
    );
    assert_eq!(launches[0].harness_options.effort.as_deref(), Some("high"));
    assert_eq!(
        launches[0].turn_approval().0.requested,
        ApprovalPolicy::Auto
    );
    let saved = ask_key.load(&root)?.unwrap();
    assert!(saved.turns.last().is_some_and(|t| t.implement_from_plan));

    // Reopen/clear-session lifecycle: detaching a persisted idle Ask tab releases it cleanly,
    // and reopening a detached Ask tab resets detached_by_clear.
    let mut record = saved;
    record.mark_terminal(InteractiveSessionStatus::Completed);
    save_interactive_session(&root, &record)?;
    if let Some(tab) = app.codex_session_tab_mut_by_id(ask_tab_id) {
        tab.status = CodexSessionStatus::Idle;
        tab.pending_first_send = None;
        tab.detached_by_clear = true;
    }
    // Reopening via continue_ask while tab is still present clears detached_by_clear.
    app.continue_ask(id);
    assert!(
        !app.codex_session_tab_ref_by_id(ask_tab_id)
            .unwrap()
            .detached_by_clear
    );

    // Once detached from panes and idle/persisted, release_saved_chat removes the old Ask tab.
    let new_id = app.next_tab_id;
    app.next_tab_id += 1;
    let replacement = app.new_chat_draft(new_id, InteractiveHarness::Codex, root.clone());
    app.tabs.push(MainTab::new(
        new_id,
        MainTabKind::CodexSession(Box::new(replacement)),
    ));
    let origin = crate::tui::shell::PlanOrigin {
        tab_id: ask_tab_id,
        session_id: record.id,
        generation: app
            .codex_session_tab_ref_by_id(ask_tab_id)
            .unwrap()
            .turn_generation,
    };
    let recovery = ComposerState::from_config_with_history(app.composer.config(), Vec::new());
    app.finish_plan_replacement(origin, new_id, recovery);
    assert!(app.tab_by_id(ask_tab_id).is_none());
    assert_eq!(app.active_pane_tab_id(), Some(new_id));
    // Continuing Ask again opens a fresh tab cleanly from the persisted record.
    app.continue_ask(id);
    assert_eq!(app.focused_ask(), Some(ask_key));
    assert!(!app.focused_chat().unwrap().detached_by_clear);
    Ok(())
}

#[test]
fn copilot_ask_unsettled_session_blocks_acp_resume_without_auto_handoff() -> anyhow::Result<()> {
    let (_tmp, root) = temp_git_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    set_ask_invocation(&root, id, HarnessKind::Copilot, None, None, None)?;
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let key = app.focused_ask().unwrap();
    let acp_path = key.dir(&root).join("acp.json");
    fs::create_dir_all(acp_path.parent().unwrap())?;
    let unsettled = crate::acp::Session {
        provider: Some(HarnessKind::Copilot),
        copilot: Some(serde_json::from_value(json!({
            "read_only": true,
            "full_access": false,
            "pending": true
        }))?),
        session_id: "cop-unsettled".into(),
        cwd: root.clone(),
        last_session_usd: None,
        opencode_context: None,
        images: Some(false),
        commands: serde_json::Value::Null,
        config: serde_json::Value::Null,
        completed_compaction_ids: Default::default(),
        writable_agent: None,
    };
    write_json(&acp_path, &unsettled)?;

    let err = key.acp_resume(&root, &root).unwrap_err();
    assert!(
        format!("{err:#}")
            .to_ascii_lowercase()
            .contains("interrupted")
            || format!("{err:#}").to_ascii_lowercase().contains("settled")
            || format!("{err:#}").to_ascii_lowercase().contains("fresh"),
        "{err:#}"
    );
    Ok(())
}

#[test]
fn reselecting_open_ask_tab_preserves_viewport_and_scroll() {
    let (_tmp, root) = temp_git_root();
    let long_answer = (1..=80)
        .map(|i| format!("- ask answer line {i:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (id, _) = write_completed_ask_task(&root, "ask", "Original question", &long_answer);
    let mut app = test_app(root.clone());
    let dashboard_id = app.active_tab_id().expect("dashboard tab");

    app.continue_ask(id);
    let ask_tab_id = app.active_tab_id().expect("ask tab");
    let _ = render_to_buffer(&mut app, 120, 30);
    app.scroll_codex_session_by_id(ask_tab_id, -25);
    let _ = render_to_buffer(&mut app, 120, 30);
    let expected_scroll = codex_session_tab_ref(&app, ask_tab_id).scroll;
    assert!(!codex_session_tab_ref(&app, ask_tab_id).follow_tail);
    assert!(expected_scroll > 0);

    // Switch to Dashboard and re-open the same Ask via continue_ask_execution.
    app.activate_tab_by_id(dashboard_id);
    let _ = render_to_buffer(&mut app, 120, 30);
    let tabs_before = app.tabs.len();
    app.continue_ask_execution(id, None);
    let _ = render_to_buffer(&mut app, 120, 30);

    assert_eq!(app.tabs.len(), tabs_before);
    assert_eq!(app.active_tab_id(), Some(ask_tab_id));
    assert!(!codex_session_tab_ref(&app, ask_tab_id).follow_tail);
    assert_eq!(
        codex_session_tab_ref(&app, ask_tab_id).scroll,
        expected_scroll
    );
}

#[test]
fn reselecting_open_session_card_and_transcript_file_across_panes_preserves_viewport() {
    let (_tmp, root) = temp_root();
    let mut app = test_app(root.clone());
    let dashboard_id = app.active_tab_id().expect("dashboard tab");

    // 1. Standalone interactive session card across split panes.
    let mut chat_tab = codex_session_stub("Live Session");
    chat_tab.cwd = root.clone();
    chat_tab.state_dir = root.clone();
    chat_tab.status = CodexSessionStatus::Idle;
    chat_tab.active_turn_generation = None;
    let body = (1..=80)
        .map(|i| format!("- session line {i:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    append_codex_session_semantic_event(&mut chat_tab, TranscriptEvent::agent(body));
    let session_id = chat_tab.session_id;
    let chat_tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(chat_tab)));
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Live Session".into(),
        root.clone(),
        None,
        vec![],
        vec![],
        chat_tab_id,
    );
    record.id = session_id;
    app.interactive_sessions.push(record);
    let _ = render_to_buffer(&mut app, 140, 30);
    app.split_active_pane(PaneAxis::Horizontal);
    assert_eq!(app.pane_tree.leaf_count(), 2);
    let _ = render_to_buffer(&mut app, 140, 30);
    app.scroll_codex_session_by_id(chat_tab_id, -20);
    let _ = render_to_buffer(&mut app, 140, 30);
    let expected_chat_scroll = codex_session_tab_ref(&app, chat_tab_id).scroll;
    assert!(!codex_session_tab_ref(&app, chat_tab_id).follow_tail);
    assert!(expected_chat_scroll > 0);

    app.activate_tab_by_id(dashboard_id);
    let _ = render_to_buffer(&mut app, 140, 30);
    let tabs_before = app.tabs.len();
    app.open_interactive_session_card(session_id);
    let _ = render_to_buffer(&mut app, 140, 30);
    assert_eq!(app.tabs.len(), tabs_before);
    assert_eq!(app.active_tab_id(), Some(chat_tab_id));
    assert!(!codex_session_tab_ref(&app, chat_tab_id).follow_tail);
    assert_eq!(
        codex_session_tab_ref(&app, chat_tab_id).scroll,
        expected_chat_scroll
    );

    // 2. Read-only session transcript file opened from Dashboard reuses across split panes.
    let transcript_path = forgra_root(&root)
        .join("codex-sessions")
        .join("readonly-session.md");
    fs::create_dir_all(transcript_path.parent().unwrap()).unwrap();
    let transcript_body = (1..=80)
        .map(|i| format!("- readonly transcript line {i:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
        &transcript_path,
        encoded_transcript(&TranscriptEvent::agent(transcript_body)),
    )
    .unwrap();
    let mut readonly_record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Readonly Session".into(),
        root.clone(),
        Some(transcript_path.clone()),
        vec![],
        vec![],
        999,
    );
    readonly_record.live_tab_id = None;
    readonly_record.status = InteractiveSessionStatus::Completed;
    let readonly_id = readonly_record.id;
    app.interactive_sessions.push(readonly_record);

    // Open in Pane 2, scroll up, switch to Dashboard in Pane 1, then reopen via card.
    app.activate_tab_by_id(chat_tab_id);
    app.open_interactive_session_card(readonly_id);
    let file_tab_id = app.active_tab_id().expect("readonly file tab");
    assert!(matches!(
        app.tab_by_id(file_tab_id).map(|t| &t.kind),
        Some(MainTabKind::File(file)) if file.path == transcript_path
    ));
    if let Some(MainTab {
        kind: MainTabKind::File(file),
        ..
    }) = app.tab_mut_by_id(file_tab_id)
    {
        file.scroll = 18;
    }
    let _ = render_to_buffer(&mut app, 140, 30);

    app.activate_tab_by_id(dashboard_id);
    let _ = render_to_buffer(&mut app, 140, 30);
    let tabs_before = app.tabs.len();
    app.open_interactive_session_card(readonly_id);
    let _ = render_to_buffer(&mut app, 140, 30);
    assert_eq!(
        app.tabs.len(),
        tabs_before,
        "must reuse existing read-only transcript file tab across panes"
    );
    assert_eq!(app.active_tab_id(), Some(file_tab_id));
    let MainTabKind::File(file) = &app.tab_by_id(file_tab_id).unwrap().kind else {
        panic!("expected FileTab");
    };
    assert_eq!(file.scroll, 18);
}
