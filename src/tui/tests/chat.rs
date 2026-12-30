use super::*;

#[test]
fn interactive_harness_metadata_round_trips() {
    for (harness, kind, command) in [
        (InteractiveHarness::Codex, HarnessKind::Codex, "codex"),
        (
            InteractiveHarness::Antigravity,
            HarnessKind::Antigravity,
            "agy",
        ),
    ] {
        let id = kind.harness_id();
        assert_eq!(InteractiveHarness::from_id(id), Some(harness));
        assert_eq!(harness.id(), id);
        assert_eq!(harness.label(), kind.display_name());
        assert_eq!(harness.harness_kind(), kind);
        assert_eq!(harness.command(), command);
    }
    assert_eq!(
        InteractiveHarness::from_id("agy"),
        Some(InteractiveHarness::Antigravity)
    );
    assert_eq!(
        InteractiveHarness::from_id("claude"),
        Some(InteractiveHarness::Claude)
    );
    assert_eq!(InteractiveHarness::from_id("missing"), None);

    for (preset, id, label) in [
        (InteractivePreset::Default, "default", "Default"),
        (InteractivePreset::Plan, "plan", "Plan"),
        (InteractivePreset::Review, "review", "Review"),
    ] {
        assert_eq!(InteractivePreset::from_id(id), Some(preset));
        assert_eq!(preset.id(), id);
        assert_eq!(preset.label(), label);
    }
    assert_eq!(InteractivePreset::from_id("missing"), None);
}

#[test]
fn codex_limit_percent_tone_uses_elapsed_window_pace() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(40.0, 100, Some(now + 50 * 60), false, now),
        FooterTone::Muted
    );
    assert_eq!(
        limit_percent_tone(26.0, 100, Some(now + 80 * 60), false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(31.0, 100, Some(now + 80 * 60), false, now),
        FooterTone::Error
    );
    assert_eq!(
        limit_percent_tone(9.0, 100, Some(now + 95 * 60), false, now),
        FooterTone::Muted
    );
}

#[test]
fn codex_limit_percent_tone_uses_static_fallback_without_resets_at() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(69.0, 300, None, false, now),
        FooterTone::Muted
    );
    assert_eq!(
        limit_percent_tone(70.0, 300, None, false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(89.0, 300, None, false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(90.0, 300, None, false, now),
        FooterTone::Error
    );
}

#[test]
fn codex_limit_percent_tone_forces_red_when_rate_limit_reached() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(0.0, 300, Some(now + 300 * 60), true, now),
        FooterTone::Error
    );
}

#[test]
fn codex_rate_limit_parser_prefers_canonical_aggregate_bucket() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "primary": {
                        "windowDurationMins": 300,
                        "usedPercent": 4,
                        "resetsAt": 1_700_001_800_i64
                    },
                    "secondary": {
                        "windowDurationMins": 10080,
                        "usedPercent": 35,
                        "resetsAt": 1_700_604_800_i64
                    }
                }
            },
            "rateLimits": {
                "primary": {
                    "windowDurationMins": 300,
                    "usedPercent": 99,
                    "resetsAt": 2_700_001_800_i64
                },
                "secondary": {
                    "windowDurationMins": 10080,
                    "usedPercent": 99,
                    "resetsAt": 2_700_604_800_i64
                }
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    let five_hour = limits.codex_five_hour_window().unwrap();
    let weekly = limits.codex_weekly_window().unwrap();
    assert_eq!(five_hour.used_percent, 99.0);
    assert_eq!(weekly.used_percent, 99.0);
    assert_eq!(five_hour.resets_at_epoch_secs, Some(2_700_001_800));
    assert_eq!(weekly.resets_at_epoch_secs, Some(2_700_604_800));
}

#[test]
fn codex_rate_limit_parser_falls_back_when_aggregate_bucket_missing() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "secondary": { "windowDurationMins": 10080, "usedPercent": 35 },
                    "primary": { "windowDurationMins": 300, "usedPercent": 4 }
                }
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert_eq!(limits.codex_five_hour_window().unwrap().used_percent, 4.0);
    assert_eq!(limits.codex_weekly_window().unwrap().used_percent, 35.0);
}

#[test]
fn codex_rate_limit_parser_detects_rate_limit_reached_type() {
    let payload = serde_json::json!({
        "result": {
            "rateLimits": {
                "primary": { "windowDurationMins": 300, "usedPercent": 10 },
                "secondary": { "windowDurationMins": 10080, "usedPercent": 20 },
                "rateLimitReachedType": "rate_limit_reached"
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert!(limits.explicit_reached);
}

#[test]
fn opencode_go_picker_collisions_show_full_identifiers_and_search_both_names() {
    let entries = picker_entries_for_models(
        HarnessKind::OpenCode,
        vec![
            HarnessModel::plain("opencode-go/glm-5.4"),
            HarnessModel::plain("glm-5.4"),
            HarnessModel::plain("opencode-go/gpt-6-luna"),
        ],
        [],
    );
    assert_eq!(
        entries,
        [
            PickerEntry {
                label: "opencode-go/glm-5.4".to_owned(),
                value: "opencode-go/glm-5.4".to_owned(),
            },
            PickerEntry {
                label: "glm-5.4".to_owned(),
                value: "glm-5.4".to_owned(),
            },
            PickerEntry {
                label: "gpt-6-luna".to_owned(),
                value: "opencode-go/gpt-6-luna".to_owned(),
            },
        ]
    );
    let short = filter_picker_entries_for_query(entries.clone(), "glm-5");
    assert_eq!(
        short
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/glm-5.4", "glm-5.4"]
    );
    let full = filter_picker_entries_for_query(entries, "opencode-go/glm");
    assert_eq!(
        full.iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/glm-5.4"]
    );
}

#[test]
fn live_chat_status_variants() {
    let mut tab = codex_session_stub("Chat");
    let palette = ThemePalette::default();
    let label = |tab: &CodexSessionTab, width| {
        tab.live_status(IconMode::Unicode, 0, palette, width)
            .map(|line| line.to_string())
            .unwrap_or_default()
    };
    assert_eq!(label(&tab, 80), "◐ Working");
    tab.active_tools = 1;
    assert_eq!(label(&tab, 80), "◐ Working · 1 tool");
    tab.active_tools = 3;
    for (width, expected) in [
        (19, "◐ Working · 3 tools"),
        (18, "◐ Working · 3"),
        (12, "◐ 3"),
        (2, "◐"),
        (0, ""),
    ] {
        assert_eq!(label(&tab, width), expected);
    }
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        for frame in 0..4 {
            let line = tab.live_status(mode, frame, palette, 80).unwrap();
            assert_eq!(
                line.spans[0].content,
                super::super::tui_running_status_icon(mode, frame)
            );
            for index in [0, 2] {
                let style = line.spans[index].style;
                assert_eq!(style.fg, Some(palette.accent));
                assert!(style.add_modifier.contains(Modifier::BOLD));
            }
            assert_eq!(line.spans[1].style.fg, Some(palette.text));
        }
    }
    let mut options = codex_launch_options("");
    options.compact = true;
    tab.active_options = Some(options);
    assert_eq!(label(&tab, 80), "◐ Compacting");
    tab.pending_question = Some(codex_session_pending_question_stub());
    assert_eq!(label(&tab, 80), "? Waiting for input");
    assert_eq!(label(&tab, 10), "?");
    tab.cancellation_token.cancel();
    assert_eq!(label(&tab, 80), "◐ Stopping");
    tab.status = CodexSessionStatus::Idle;
    assert_eq!(label(&tab, 80), "");
    tab.status = CodexSessionStatus::Failed("failed".into());
    assert_eq!(label(&tab, 80), "");
}

#[test]
fn opencode_background_status_and_badges() {
    use crate::tui::agent_session::AgentSessionState;
    let mut tab = codex_session_stub("Chat");
    tab.status = CodexSessionStatus::Idle;
    tab.active_turn_generation = None;
    let palette = ThemePalette::default();
    let label = |tab: &CodexSessionTab| {
        tab.live_status(IconMode::Unicode, 0, palette, 80)
            .map(|line| line.to_string())
            .unwrap_or_default()
    };
    assert_eq!(label(&tab), "");
    tab.opencode_background.active = true;
    tab.opencode_background.tools = 2;
    tab.opencode_background.labels = vec!["sleep 30".into()];
    assert_eq!(label(&tab), "◐ Working · 2 tools");
    assert_eq!(codex_session_agent_state(&tab), AgentSessionState::Working);
    tab.opencode_background
        .dialogs
        .push_back(codex_session_pending_question_stub());
    tab.opencode_background.dialog_keys.push_back(1 << 62);
    assert_eq!(label(&tab), "? Waiting for input");
    assert_eq!(
        codex_session_agent_state(&tab),
        AgentSessionState::WaitingForInput
    );
    // Background activity alone never blocks input or lifecycle flags.
    assert!(!tab.status.is_running());
}

#[test]
fn opencode_background_confirmations_default_cancel() {
    let tab_id = 9;
    for action in [
        ConfirmAction::OpenCodePostureSwitch { tab_id },
        ConfirmAction::CloseTabWithBackground { tab_id },
        ConfirmAction::ClearChatWithBackground { tab_id },
        ConfirmAction::FreshChatWithBackground { tab_id },
        ConfirmAction::SwitchWorktreeWithBackground {
            tab_id,
            session_id: uuid::Uuid::new_v4(),
        },
        ConfirmAction::StopOpenCodeBackground { tab_id },
        ConfirmAction::QuitWithOpenCodeBackground,
    ] {
        assert!(action.requires_default_cancel());
    }
    assert!(!ConfirmAction::QuitAfterAbortAllTasks.requires_default_cancel());
}

#[test]
fn opencode_background_journal_merge_and_reconcile() {
    use super::super::codex_session::{
        background_journal_path, merge_background_events, read_background_journal,
        reconcile_background_journal,
    };
    use crate::acp::chat_host::{BackgroundKind, BackgroundStatus, background_record};
    use uuid::Uuid;
    let (_temp, root) = temp_root();
    let session_id = Uuid::new_v4();
    let mut records = Vec::new();
    let mut push = |seq: u64,
                    item: &str,
                    kind: BackgroundKind,
                    status: BackgroundStatus,
                    body: &str,
                    state: Option<&str>| {
        let mut record =
            background_record(3, 7, "bg:s:turn1".into(), item.to_owned(), kind, status);
        record.seq = seq;
        record.body = body.to_owned();
        record.state = state.map(str::to_owned);
        record.name = Some("sleep 30".into());
        records.push(record);
    };
    push(
        1,
        "bg:s:tool:t1",
        BackgroundKind::Tool,
        BackgroundStatus::Continued,
        "running",
        Some("in_progress"),
    );
    push(
        2,
        "bg:s:tool:t1",
        BackgroundKind::Tool,
        BackgroundStatus::Completed,
        "done",
        Some("completed"),
    );
    push(
        3,
        "bg:s:msg:m1",
        BackgroundKind::Message,
        BackgroundStatus::Pending,
        "background ",
        None,
    );
    push(
        4,
        "bg:s:msg:m1",
        BackgroundKind::Message,
        BackgroundStatus::Completed,
        "reply",
        None,
    );
    let events = vec![
        codex_session_prompt_marker_event(7, "first question").unwrap(),
        TranscriptEvent::agent("first reply"),
        codex_session_prompt_marker_event(8, "second question").unwrap(),
        TranscriptEvent::agent("second reply"),
    ];
    let merged = merge_background_events(events, &records);
    let bodies: Vec<String> = merged.iter().map(|event| event.body().to_owned()).collect();
    let tool_positions: Vec<usize> = merged
        .iter()
        .enumerate()
        .filter(|(_, event)| event.item_id() == Some("bg:s:tool:t1"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(tool_positions.len(), 1, "{bodies:?}");
    assert_eq!(merged[tool_positions[0]].body(), "done");
    assert!(
        bodies.iter().any(|body| body == "background reply"),
        "{bodies:?}"
    );
    let background_events: Vec<_> = merged
        .iter()
        .filter(|event| {
            matches!(event, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == "opencode/background")
        })
        .collect();
    assert_eq!(background_events.len(), 2, "{bodies:?}");
    assert!(background_events.iter().all(|event| {
        matches!(event, TranscriptEvent::ToolOutput { name: Some(name), .. } if name.contains("Background"))
    }));
    // Chronological order: background blocks sit between turn 7 and the
    // turn 8 prompt marker.
    let marker8 = bodies
        .iter()
        .position(|body| body.contains("second question"))
        .unwrap();
    assert!(tool_positions[0] < marker8);

    // Startup reconciliation marks unfinished work interrupted exactly once.
    let path = background_journal_path(&root, session_id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut pending = background_record(
        1,
        7,
        "bg:s:turn9".into(),
        "bg:s:tool:t9".into(),
        BackgroundKind::Tool,
        BackgroundStatus::Pending,
    );
    pending.seq = 1;
    pending.body = "sleep 30".into();
    std::fs::write(
        &path,
        format!("{}\n", serde_json::to_string(&pending).unwrap()),
    )
    .unwrap();
    reconcile_background_journal(&root, session_id);
    let reconciled = read_background_journal(&path);
    assert_eq!(reconciled.len(), 2);
    assert_eq!(reconciled[1].status, BackgroundStatus::Interrupted);
    reconcile_background_journal(&root, session_id);
    assert_eq!(read_background_journal(&path).len(), 2);
}

#[test]
fn opencode_background_seen_usage_and_images_stay_separate() {
    use super::super::codex_session::{
        journal_background_usage, merge_background_events, seen_background,
    };
    use crate::acp::chat_host::{BackgroundKind, BackgroundStatus, background_record};
    use crate::artifacts::RequestUsageRecord;

    let mut message = background_record(
        1,
        4,
        "bg:s:turn1".into(),
        "bg:s:msg:m1".into(),
        BackgroundKind::Message,
        BackgroundStatus::Completed,
    );
    message.seq = 1;
    message.body = "hello".into();
    let mut image = background_record(
        1,
        4,
        "bg:s:turn1".into(),
        "bg:s:msg:m1:image".into(),
        BackgroundKind::Image,
        BackgroundStatus::Completed,
    );
    image.seq = 2;
    image.body = "![Image](forgra:image/one)".into();
    let mut usage = background_record(
        1,
        4,
        "bg:s:bg-prompt-1".into(),
        "bg:s:bg-prompt-1:usage".into(),
        BackgroundKind::Usage,
        BackgroundStatus::Completed,
    );
    usage.seq = 3;
    usage.requests = vec![RequestUsageRecord {
        turn_id: Some((u64::MAX - 1).to_string()),
        input_tokens: 7,
        output_tokens: 3,
        ..Default::default()
    }];
    let mut pending_tool = background_record(
        1,
        4,
        "bg:s:turn1".into(),
        "bg:s:tool:t1".into(),
        BackgroundKind::Tool,
        BackgroundStatus::Pending,
    );
    pending_tool.seq = 4;
    let mut done_tool = pending_tool.clone();
    done_tool.seq = 5;
    done_tool.status = BackgroundStatus::Completed;
    let records = vec![message, image, usage, pending_tool, done_tool];
    let seen = seen_background(&records);
    assert!(seen.messages.contains_key("bg:s:msg:m1"));
    assert!(seen.messages.contains_key("bg:s:msg:m1:image"));
    assert!(seen.usage_items.contains("bg:s:bg-prompt-1:usage"));
    assert!(seen.turn_keys.contains("bg:s:bg-prompt-1"));
    assert!(!seen.turn_keys.contains("bg:s:turn1"));
    assert!(seen.terminal_tools.contains("bg:s:tool:t1"));
    assert!(seen.provider_turns >= 1);
    let merged = merge_background_events(Vec::new(), &records);
    let items: Vec<_> = merged.iter().filter_map(|event| event.item_id()).collect();
    assert!(items.contains(&"bg:s:msg:m1"), "{items:?}");
    assert!(items.contains(&"bg:s:msg:m1:image"), "{items:?}");
    assert!(
        merged
            .iter()
            .any(|event| event.body() == "hello" && event.item_id() == Some("bg:s:msg:m1"))
    );
    let restored_usage = journal_background_usage(&records);
    assert_eq!(restored_usage.len(), 1);
    let expected_turn = (u64::MAX - 1).to_string();
    assert_eq!(
        restored_usage[0].turn_id.as_deref(),
        Some(expected_turn.as_str())
    );
    assert_eq!(restored_usage[0].input_tokens, 7);
}

#[test]
fn interactive_key_encoding() {
    assert_eq!(
        encode_key_for_pty(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(vec![3])
    );
    assert_eq!(
        encode_key_for_pty(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
        Some(b"\x1b[D".to_vec())
    );
}

#[test]
fn clear_and_review_protect_live_muse_and_opencode_work_and_clear_composer() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());

    // Helper to push a focused non-draft interactive chat tab.
    let make_chat = |app: &mut TuiApp, harness: InteractiveHarness| -> u64 {
        let tab_id = app.next_tab_id;
        app.next_tab_id += 1;
        let mut tab = app.new_chat_draft(tab_id, harness, root.clone());
        tab.is_draft = false;
        tab.title = format!("{} chat", harness.label());
        app.push_tab_with_id_dashboard_pane(tab_id, MainTabKind::CodexSession(Box::new(tab)));
        app.activate_tab_by_id(tab_id);
        app.focus_pane = FocusPane::Composer;
        app.composer.focus = ComposerFocus::Prompt;
        tab_id
    };

    // 1. Muse chat with a running foreground turn: typed `/clear`, clicked `/clear`,
    // and `/review` all prompt `ConfirmAction::ClearMuseChat`.
    let muse_tab_id = make_chat(&mut app, InteractiveHarness::Muse);
    {
        let chat = app.codex_session_tab_mut_by_id(muse_tab_id).unwrap();
        chat.status = CodexSessionStatus::Running;
        chat.active_turn_generation = Some(1);
    }
    let muse_token = app
        .codex_session_tab_ref_by_id(muse_tab_id)
        .unwrap()
        .cancellation_token
        .clone();

    app.composer.set_prompt("/clear".to_owned());
    app.submit_slash_command(&app_tx, &log_tx).unwrap();
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::ClearMuseChat { tab_id })) if tab_id == muse_tab_id
    ));
    assert!(!muse_token.is_cancelled());
    app.confirmation = None;
    app.pending_clear_chat_done = None;

    app.composer.set_prompt("/clear".to_owned());
    app.composer.cursor = app.composer.prompt.len();
    let clear_cmd = app
        .composer_slash_command_matches()
        .into_iter()
        .find(|cmd| cmd.name == "/clear")
        .expect("/clear slash command");
    app.click_slash_command(&clear_cmd);
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::ClearMuseChat { tab_id })) if tab_id == muse_tab_id
    ));
    app.confirmation = None;
    app.pending_clear_chat_done = None;

    app.composer.set_prompt("/review check this".to_owned());
    app.submit_interactive_launch(
        None,
        "check this",
        &app_tx,
        SubmissionIntent::Review(crate::tui::ReviewTarget::Custom),
    )
    .unwrap();
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::ClearMuseChat { tab_id })) if tab_id == muse_tab_id
    ));
    // Confirming cancels the foreground Muse turn and launches the review chat.
    let (_, action) = app.confirmation.take().unwrap();
    app.execute_confirmed(action, &app_tx, &log_tx).unwrap();
    assert!(muse_token.is_cancelled());
    assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);

    // 2. Muse chat with background-only work also prompts `ClearMuseChat`.
    let muse_bg_tab_id = make_chat(&mut app, InteractiveHarness::Muse);
    {
        let chat = app.codex_session_tab_mut_by_id(muse_bg_tab_id).unwrap();
        chat.status = CodexSessionStatus::Idle;
        chat.active_turn_generation = None;
        chat.muse_background_active = true;
    }
    app.clear_chat_in_place();
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::ClearMuseChat { tab_id })) if tab_id == muse_bg_tab_id
    ));
    app.confirmation = None;
    app.pending_clear_chat_done = None;

    // 3. Non-chat-tree OpenCode chat with active background work: `/review`
    // prompts `ClearChatWithBackground` without launching early, then launches
    // and clears composer prompt + resets preset upon confirmation.
    let oc_bg_tab_id = make_chat(&mut app, InteractiveHarness::OpenCode);
    {
        let chat = app.codex_session_tab_mut_by_id(oc_bg_tab_id).unwrap();
        chat.status = CodexSessionStatus::Idle;
        chat.opencode_background.active = true;
    }
    let launches_before = app.captured_chat_launches.as_ref().unwrap().len();
    app.composer.set_prompt("/review inspect diff".to_owned());
    app.submit_interactive_launch(
        None,
        "inspect diff",
        &app_tx,
        SubmissionIntent::Review(crate::tui::ReviewTarget::Custom),
    )
    .unwrap();
    assert!(matches!(
        app.confirmation,
        Some((_, ConfirmAction::ClearChatWithBackground { tab_id })) if tab_id == oc_bg_tab_id
    ));
    assert_eq!(
        app.captured_chat_launches.as_ref().unwrap().len(),
        launches_before
    );
    let (_, action) = app.confirmation.take().unwrap();
    app.execute_confirmed(action, &app_tx, &log_tx).unwrap();
    assert_eq!(
        app.captured_chat_launches.as_ref().unwrap().len(),
        launches_before + 1
    );
    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);

    // 4. Non-chat-tree OpenCode running foreground turn: `/clear` detaches the
    // tab without closing its host (so the turn can finish and clean up later).
    let oc_fg_tab_id = make_chat(&mut app, InteractiveHarness::OpenCode);
    let handle = crate::acp::chat_host::test_handle(
        1,
        crate::acp::chat_host::LaunchPosture {
            provider: crate::acp::provider::Provider::OpenCode,
            cwd: root.to_string(),
            read_only: false,
            role: None,
            full_access: false,
            executable: "opencode".into(),
            args: vec!["acp".into()],
            env: Vec::new(),
            environment: None,
        },
    );
    let dummy_host = super::super::codex_session::OpenCodeChatHost::for_test(handle);
    {
        let chat = app.codex_session_tab_mut_by_id(oc_fg_tab_id).unwrap();
        chat.status = CodexSessionStatus::Running;
        chat.opencode_host = Some(dummy_host);
    }
    app.clear_chat_in_place();
    assert!(app.confirmation.is_none());
    let detached = app
        .codex_session_tab_ref_by_id(oc_fg_tab_id)
        .expect("detached running OpenCode tab retained");
    assert!(detached.detached_by_clear);
    assert!(
        detached.opencode_host.is_some(),
        "running OpenCode foreground host must stay attached after /clear"
    );
}
