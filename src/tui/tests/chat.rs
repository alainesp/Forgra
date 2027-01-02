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

fn push_multiline_chat_tab(
    app: &mut TuiApp,
    root: &Utf8Path,
    harness: InteractiveHarness,
    line_count: usize,
) -> u64 {
    let tab_id = app.next_tab_id;
    app.next_tab_id += 1;
    let mut tab = app.new_chat_draft(tab_id, harness, root.to_path_buf());
    tab.is_draft = false;
    tab.title = format!("{} chat {tab_id}", harness.label());
    let body = (1..=line_count)
        .map(|i| format!("- row-{i:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    tab.semantic_transcript.append(
        TranscriptEvent::agent(body),
        &mut tab.semantic_overflow,
        tab.markdown_log_path.as_str(),
    );
    tab.semantic_transcript_version = 1;
    app.push_tab_with_id_dashboard_pane(tab_id, MainTabKind::CodexSession(Box::new(tab)));
    app.activate_tab_by_id(tab_id);
    tab_id
}

fn transcript_body_hit(app: &TuiApp, tab_id: u64) -> CodexSessionTranscriptBodyHit {
    *app.layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == tab_id)
        .expect("codex session transcript body hit")
}

#[test]
fn interactive_session_page_scrolling_uses_viewport_minus_one_clamps_and_tracks_viewports() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let tab_id = push_multiline_chat_tab(&mut app, &root, InteractiveHarness::Codex, 120);
    app.focus_pane = FocusPane::Main;

    let _guard = crate::tui::guarded_fs::forbid_io();

    let _ = render_to_buffer(&mut app, 100, 30);
    let hit = transcript_body_hit(&app, tab_id);
    assert!(
        hit.area.height > 11,
        "expected viewport height distinct from legacy 10-line jump, got {}",
        hit.area.height
    );
    let step = usize::from(hit.area.height).saturating_sub(1).max(1);
    let max_scroll = hit
        .row_count
        .saturating_sub(usize::from(hit.area.height).max(1));
    assert!(max_scroll > step * 2, "{max_scroll} vs {step}");
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, max_scroll);

    // PageUp disables follow_tail and moves up by viewport - 1 (keeping 1 overlapping row).
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    assert_eq!(
        codex_session_tab_ref(&app, tab_id).scroll,
        max_scroll - step
    );

    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, tab_id).scroll,
        max_scroll - step * 2
    );

    // PageDown moves down by viewport - 1 and re-engages follow_tail upon reaching max_scroll.
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    assert_eq!(
        codex_session_tab_ref(&app, tab_id).scroll,
        max_scroll - step
    );

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, max_scroll);

    // Immediate clamping: PageDown with fewer than a full page remaining clamps to max_scroll
    // so an immediate PageUp before redraw steps back from max_scroll rather than an overshoot.
    for _ in 0..3 {
        app.handle_key(
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, max_scroll - 3);
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, max_scroll);
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, tab_id).scroll,
        max_scroll - step
    );
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);

    // Dynamic viewport sizing: terminal resize changes hit height and page step.
    app.follow_chat_tail(tab_id);
    let _ = render_to_buffer(&mut app, 100, 18);
    let resized_hit = transcript_body_hit(&app, tab_id);
    assert!(resized_hit.area.height < hit.area.height);
    let resized_step = usize::from(resized_hit.area.height)
        .saturating_sub(1)
        .max(1);
    let resized_max = resized_hit
        .row_count
        .saturating_sub(usize::from(resized_hit.area.height).max(1));
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, tab_id).scroll,
        resized_max - resized_step
    );

    // Growing the embedded composer with a multiline draft shrinks the transcript viewport
    // and updates the page step accordingly.
    app.follow_chat_tail(tab_id);
    let _ = render_to_buffer(&mut app, 100, 26);
    let baseline_hit = transcript_body_hit(&app, tab_id);
    app.composer
        .set_prompt("line 1\nline 2\nline 3\nline 4\nline 5".to_owned());
    let _ = render_to_buffer(&mut app, 100, 26);
    let shrunk_hit = transcript_body_hit(&app, tab_id);
    assert!(shrunk_hit.area.height < baseline_hit.area.height);
    let shrunk_step = usize::from(shrunk_hit.area.height).saturating_sub(1).max(1);
    let shrunk_max = shrunk_hit
        .row_count
        .saturating_sub(usize::from(shrunk_hit.area.height).max(1));
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, tab_id).scroll,
        shrunk_max - shrunk_step
    );
    app.composer.clear_prompt();

    // Tiny 1-row viewport floors step at 1.
    let tiny_tab_id = push_multiline_chat_tab(&mut app, &root, InteractiveHarness::Codex, 40);
    app.codex_session_tab_mut_by_id(tiny_tab_id)
        .unwrap()
        .transcript_only = true;
    app.focus_pane = FocusPane::Main;
    app.layout.codex_session_transcript_body_hits.clear();
    let mut tiny_terminal = Terminal::new(TestBackend::new(60, 3)).unwrap();
    tiny_terminal
        .draw(|frame| {
            app.render_codex_session_tab(frame, Rect::new(0, 0, 60, 3), tiny_tab_id, true)
        })
        .unwrap();
    let tiny_hit = transcript_body_hit(&app, tiny_tab_id);
    assert_eq!(tiny_hit.area.height, 1);
    let tiny_max = tiny_hit.row_count.saturating_sub(1);
    assert_eq!(codex_session_tab_ref(&app, tiny_tab_id).scroll, tiny_max);
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, tiny_tab_id).scroll,
        tiny_max - 1
    );
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(codex_session_tab_ref(&app, tiny_tab_id).scroll, tiny_max);
    drop(_guard);

    // Split panes: two chat tabs with different rendered viewport heights each use their own hit.
    let (mut split_app, split_tx, split_logs) = test_app_with_channels(root.clone());
    let tall_tab = push_multiline_chat_tab(&mut split_app, &root, InteractiveHarness::Codex, 120);
    split_app
        .codex_session_tab_mut_by_id(tall_tab)
        .unwrap()
        .transcript_only = true;
    let short_tab = push_multiline_chat_tab(&mut split_app, &root, InteractiveHarness::Claude, 120);
    let first_pane = split_app.active_pane_id;
    let second_pane = split_app.next_pane_id;
    split_app.next_pane_id += 1;
    split_app
        .pane_tree
        .split_pane(
            first_pane,
            PaneAxis::Horizontal,
            second_pane,
            PaneSplitSource::MoveActiveTab,
        )
        .expect("split pane");
    assert!(
        split_app
            .pane_tree
            .set_active_tab_for_pane(first_pane, Some(tall_tab))
    );
    assert!(
        split_app
            .pane_tree
            .set_active_tab_for_pane(second_pane, Some(short_tab))
    );
    split_app.active_pane_id = second_pane;
    split_app.sync_active_tab_index_from_pane();
    split_app.focus_pane = FocusPane::Main;

    let _split_guard = crate::tui::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut split_app, 140, 32);
    let tall_hit = transcript_body_hit(&split_app, tall_tab);
    let short_hit = transcript_body_hit(&split_app, short_tab);
    assert!(
        tall_hit.area.height > short_hit.area.height,
        "transcript-only pane ({}) should be taller than embedded-composer pane ({})",
        tall_hit.area.height,
        short_hit.area.height
    );
    let tall_max = tall_hit
        .row_count
        .saturating_sub(usize::from(tall_hit.area.height).max(1));
    let short_max = short_hit
        .row_count
        .saturating_sub(usize::from(short_hit.area.height).max(1));
    let short_step = usize::from(short_hit.area.height).saturating_sub(1).max(1);
    split_app
        .handle_key(
            KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
            &split_tx,
            &split_logs,
        )
        .unwrap();
    assert_eq!(
        codex_session_tab_ref(&split_app, short_tab).scroll,
        short_max - short_step
    );
    assert_eq!(codex_session_tab_ref(&split_app, tall_tab).scroll, tall_max);

    split_app.active_pane_id = first_pane;
    split_app.sync_active_tab_index_from_pane();
    let tall_step = usize::from(tall_hit.area.height).saturating_sub(1).max(1);
    assert_ne!(tall_step, short_step);
    split_app
        .handle_key(
            KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
            &split_tx,
            &split_logs,
        )
        .unwrap();
    assert_eq!(
        codex_session_tab_ref(&split_app, tall_tab).scroll,
        tall_max - tall_step
    );
    assert_eq!(
        codex_session_tab_ref(&split_app, short_tab).scroll,
        short_max - short_step
    );
}

#[test]
fn interactive_session_page_scrolling_covers_ask_transcript_only_proposal_pinned_call_and_sections()
{
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    // 1. Ask tab + Plan proposal bar + transcript-only tab.
    let ask_tab_id = push_multiline_chat_tab(&mut app, &root, InteractiveHarness::Codex, 120);
    {
        let tab = app.codex_session_tab_mut_by_id(ask_tab_id).unwrap();
        tab.ask = Some(super::super::ask_chat::AskKey {
            task: uuid::Uuid::new_v4(),
            sequence: 1,
        });
    }

    let _guard = crate::tui::guarded_fs::forbid_io();

    app.focus_pane = FocusPane::Main;
    let _ = render_to_buffer(&mut app, 100, 30);
    let ask_hit = transcript_body_hit(&app, ask_tab_id);
    let ask_step = usize::from(ask_hit.area.height).saturating_sub(1).max(1);
    let ask_max = ask_hit
        .row_count
        .saturating_sub(usize::from(ask_hit.area.height).max(1));
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, ask_tab_id).scroll,
        ask_max - ask_step
    );

    // Activate Plan proposal review bar on the same session and confirm PageUp/PageDown
    // through plan_key use the shrunk proposal-bar viewport height minus 1.
    app.follow_chat_tail(ask_tab_id);
    app.composer.interactive_preset = InteractivePreset::Plan;
    app.composer.clear_prompt();
    let generation = codex_session_tab_ref(&app, ask_tab_id).turn_generation;
    app.codex_session_tab_mut_by_id(ask_tab_id)
        .unwrap()
        .proposal = Some(crate::tui::shell::PlanProposal::new(
        generation,
        "# Plan\n\n1. Step one".to_owned(),
    ));
    let _ = render_to_buffer(&mut app, 100, 30);
    assert!(app.plan_visible());
    let proposal_hit = transcript_body_hit(&app, ask_tab_id);
    let proposal_step = usize::from(proposal_hit.area.height)
        .saturating_sub(1)
        .max(1);
    let proposal_max = proposal_hit
        .row_count
        .saturating_sub(usize::from(proposal_hit.area.height).max(1));
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, ask_tab_id).scroll,
        proposal_max - proposal_step
    );
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(codex_session_tab_ref(&app, ask_tab_id).scroll, proposal_max);
    assert!(codex_session_tab_ref(&app, ask_tab_id).follow_tail);

    // Transcript-only tab pages by its full inner height minus 1.
    let ro_tab_id = push_multiline_chat_tab(&mut app, &root, InteractiveHarness::Antigravity, 120);
    app.codex_session_tab_mut_by_id(ro_tab_id)
        .unwrap()
        .transcript_only = true;
    app.focus_pane = FocusPane::Main;
    let _ = render_to_buffer(&mut app, 100, 30);
    let ro_hit = transcript_body_hit(&app, ro_tab_id);
    let ro_step = usize::from(ro_hit.area.height).saturating_sub(1).max(1);
    let ro_max = ro_hit
        .row_count
        .saturating_sub(usize::from(ro_hit.area.height).max(1));
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, ro_tab_id).scroll,
        ro_max - ro_step
    );

    // 2. Expanded tool call with pinned call header: consecutive PageDown presses
    // display every detail row beneath row 0 without skipping a row.
    let tool_tab_id = app.next_tab_id;
    app.next_tab_id += 1;
    let mut tool_tab = app.new_chat_draft(tool_tab_id, InteractiveHarness::Codex, root.clone());
    tool_tab.is_draft = false;
    tool_tab.title = "pinned call chat".to_owned();
    let detail_lines = (1..=40)
        .map(|i| format!("detail-row-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    tool_tab.semantic_transcript.append(
        TranscriptEvent::agent("Intro before tool call"),
        &mut tool_tab.semantic_overflow,
        tool_tab.markdown_log_path.as_str(),
    );
    tool_tab.semantic_transcript.append(
        TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".to_owned()),
            Some("command".to_owned()),
            detail_lines,
        )
        .with_command(Some("cargo test".to_owned()))
        .with_status(Some("completed".to_owned())),
        &mut tool_tab.semantic_overflow,
        tool_tab.markdown_log_path.as_str(),
    );
    tool_tab.semantic_transcript.append(
        TranscriptEvent::agent("Outro after tool call"),
        &mut tool_tab.semantic_overflow,
        tool_tab.markdown_log_path.as_str(),
    );
    tool_tab.semantic_transcript_version = 1;
    app.push_tab_with_id_dashboard_pane(tool_tab_id, MainTabKind::CodexSession(Box::new(tool_tab)));
    app.activate_tab_by_id(tool_tab_id);
    app.focus_pane = FocusPane::Main;

    // Render once to discover fold IDs, expand group + call, then render again.
    let _ = render_to_buffer(&mut app, 100, 24);
    let group_id = codex_session_tab_ref(&app, tool_tab_id)
        .render_cache
        .as_ref()
        .unwrap()
        .header_lines
        .iter()
        .find_map(|(_, id)| matches!(id, FoldId::Group(_)).then_some(*id))
        .expect("activity group fold");
    app.toggle_transcript_fold(tool_tab_id, group_id);
    let _ = render_to_buffer(&mut app, 100, 24);
    let call_id = codex_session_tab_ref(&app, tool_tab_id)
        .render_cache
        .as_ref()
        .unwrap()
        .header_lines
        .iter()
        .find_map(|(_, id)| matches!(id, FoldId::Call(_)).then_some(*id))
        .expect("tool call fold");
    app.toggle_transcript_fold(tool_tab_id, call_id);
    let _ = render_to_buffer(&mut app, 100, 24);

    let call_range = codex_session_tab_ref(&app, tool_tab_id)
        .render_cache
        .as_ref()
        .unwrap()
        .body
        .call_rows
        .first()
        .cloned()
        .expect("expanded call row range");
    {
        let tab = app.codex_session_tab_mut_by_id(tool_tab_id).unwrap();
        tab.follow_tail = false;
        tab.scroll = call_range.start;
    }

    let mut seen_details = BTreeSet::new();
    let mut saw_pinned_header = false;
    for _ in 0..15 {
        let buffer = render_to_buffer(&mut app, 100, 24);
        let hit = transcript_body_hit(&app, tool_tab_id);
        let scroll = codex_session_tab_ref(&app, tool_tab_id).scroll;
        if codex_session_tab_ref(&app, tool_tab_id)
            .render_cache
            .as_ref()
            .unwrap()
            .body
            .pinned_call_row(scroll)
            == Some(call_range.start)
        {
            saw_pinned_header = true;
        }
        let mut viewport_text = String::new();
        for y in hit.area.y..hit.area.bottom() {
            for x in hit.area.x..hit.area.right() {
                viewport_text.push_str(buffer[(x, y)].symbol());
            }
            viewport_text.push('\n');
        }
        for i in 1..=40 {
            if viewport_text.contains(&format!("detail-row-{i:02}")) {
                seen_details.insert(i);
            }
        }
        if codex_session_tab_ref(&app, tool_tab_id).follow_tail {
            break;
        }
        app.handle_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(
        saw_pinned_header,
        "expected pinned call header to activate while paging through tall tool call"
    );
    let missing: Vec<usize> = (1..=40).filter(|i| !seen_details.contains(i)).collect();
    assert!(
        missing.is_empty(),
        "pinned call header must not hide unread detail rows across PageDown: missing {missing:?}"
    );

    // 3. Multi-section indexed history: PageUp / PageDown stops at the section edge first,
    // then crosses to the adjacent section on the next press.
    let hist_tab_id = app.next_tab_id;
    app.next_tab_id += 1;
    let mut hist_tab = app.new_chat_draft(hist_tab_id, InteractiveHarness::Codex, root.clone());
    hist_tab.is_draft = false;
    hist_tab.title = "multi-section history".to_owned();
    let hist_body = (1..=60)
        .map(|i| format!("- section-row-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut source = SemanticTranscriptSource::from_replay(vec![TranscriptEvent::agent(hist_body)]);
    source.page_counts = BTreeMap::from([(usize::MAX, 2)]);
    hist_tab.history = Some((1, source));
    hist_tab.semantic_transcript_version = 1;
    app.push_tab_with_id_dashboard_pane(hist_tab_id, MainTabKind::CodexSession(Box::new(hist_tab)));
    app.activate_tab_by_id(hist_tab_id);
    app.focus_pane = FocusPane::Main;

    let _ = render_to_buffer(&mut app, 100, 24);
    let hist_hit = transcript_body_hit(&app, hist_tab_id);
    let hist_max = hist_hit
        .row_count
        .saturating_sub(usize::from(hist_hit.area.height).max(1));
    assert!(hist_max > 6, "{hist_max}");

    // Near top of section 1: first PageUp stops at row 0 without switching sections;
    // second PageUp at row 0 crosses into section 0.
    {
        let tab = app.codex_session_tab_mut_by_id(hist_tab_id).unwrap();
        tab.follow_tail = false;
        tab.scroll = 4;
    }
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(codex_session_tab_ref(&app, hist_tab_id).scroll, 0);
    assert_eq!(app.transcript_fold_states[&hist_tab_id].section, Some(1));
    assert_eq!(app.transcript_fold_states[&hist_tab_id].page_jump, None);

    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.transcript_fold_states[&hist_tab_id].section, Some(0));
    assert_eq!(
        app.transcript_fold_states[&hist_tab_id].page_jump,
        Some((usize::MAX, false))
    );

    // Near bottom of section 0: first PageDown clamps to max_scroll without switching sections;
    // second PageDown at max_scroll crosses into section 1.
    app.transcript_fold_states
        .entry(hist_tab_id)
        .or_default()
        .page_jump = None;
    {
        let tab = app.codex_session_tab_mut_by_id(hist_tab_id).unwrap();
        tab.follow_tail = false;
        tab.scroll = hist_max - 3;
    }
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(codex_session_tab_ref(&app, hist_tab_id).scroll, hist_max);
    assert_eq!(app.transcript_fold_states[&hist_tab_id].section, Some(0));
    assert_eq!(app.transcript_fold_states[&hist_tab_id].page_jump, None);

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.transcript_fold_states[&hist_tab_id].section, Some(1));
    assert_eq!(
        app.transcript_fold_states[&hist_tab_id].page_jump,
        Some((usize::MAX, true))
    );
}

#[test]
fn embedded_composer_forwards_unmodified_page_keys_and_respects_popups_modifiers_and_global_composer()
 {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let tab_id = push_multiline_chat_tab(&mut app, &root, InteractiveHarness::Codex, 120);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("draft prompt text".to_owned());
    app.composer.cursor = "draft prompt".len();
    for _ in 0..4 {
        app.handle_key(
            KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    let expected_prompt = app.composer.prompt.clone();
    let expected_cursor = app.composer.cursor;
    let expected_selection = app.composer.selection;
    assert!(expected_selection.is_some());

    let _guard = crate::tui::guarded_fs::forbid_io();

    let _ = render_to_buffer(&mut app, 100, 30);
    let hit = transcript_body_hit(&app, tab_id);
    let step = usize::from(hit.area.height).saturating_sub(1).max(1);
    let max_scroll = hit
        .row_count
        .saturating_sub(usize::from(hit.area.height).max(1));
    assert!(app.focused_codex_session_embeds_composer());
    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, max_scroll);

    // Unmodified PageUp/PageDown from Prompt focus scrolls transcript while preserving
    // composer focus, draft, cursor, and text selection.
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, tab_id).scroll,
        max_scroll - step
    );
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, expected_prompt);
    assert_eq!(app.composer.cursor, expected_cursor);
    assert_eq!(app.composer.selection, expected_selection);

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, max_scroll);
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, expected_prompt);
    assert_eq!(app.composer.cursor, expected_cursor);
    assert_eq!(app.composer.selection, expected_selection);

    // Non-prompt embedded composer chip (e.g. Model) also forwards PageUp/PageDown
    // without moving focus away from the chip.
    app.composer.focus = ComposerFocus::Model;
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        codex_session_tab_ref(&app, tab_id).scroll,
        max_scroll - step
    );
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Model);

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, max_scroll);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Model);

    // Move transcript to middle so both PageUp and PageDown would visibly change scroll.
    app.composer.focus = ComposerFocus::Prompt;
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let mid_scroll = max_scroll - step;
    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, mid_scroll);

    // Blocked when a composer popover is open.
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    for code in [KeyCode::PageUp, KeyCode::PageDown] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
        assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, mid_scroll);
    }
    app.composer.popover = None;

    // Blocked when '/' slash completion is open.
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
    for code in [KeyCode::PageUp, KeyCode::PageDown] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
        assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, mid_scroll);
    }
    app.composer.slash_completion = None;

    // Blocked when '@' file completion is open.
    app.composer.file_completion = Some(FileMentionCompletion {
        selected: 0,
        token_start: 0,
        token_end: 1,
        matches: vec![FileMentionCandidate {
            path: "src/main.rs".to_owned(),
            changed: false,
        }],
    });
    for code in [KeyCode::PageUp, KeyCode::PageDown] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
        assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, mid_scroll);
    }
    app.composer.file_completion = None;

    // Blocked when Shift, Ctrl, or Alt modifiers are held.
    for modifiers in [
        KeyModifiers::SHIFT,
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
    ] {
        for code in [KeyCode::PageUp, KeyCode::PageDown] {
            app.handle_key(KeyEvent::new(code, modifiers), &app_tx, &log_tx)
                .unwrap();
            assert_eq!(
                codex_session_tab_ref(&app, tab_id).scroll,
                mid_scroll,
                "modifier {modifiers:?} + {code:?} must not scroll transcript"
            );
        }
    }

    // Blocked in the non-embedded global composer (e.g. on Dashboard).
    app.open_core_tab(MainView::Dashboard);
    app.set_shared_composer_expanded(true);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert!(!app.focused_codex_session_embeds_composer());
    for code in [KeyCode::PageUp, KeyCode::PageDown] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
        assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, mid_scroll);
    }
}

fn seed_long_chat_tab(app: &mut TuiApp, root: &Utf8Path, lines: usize) -> u64 {
    let mut tab = codex_session_stub("Chat");
    tab.cwd = root.to_path_buf();
    tab.state_dir = root.to_path_buf();
    tab.status = CodexSessionStatus::Idle;
    tab.active_turn_generation = None;
    let body = (1..=lines)
        .map(|i| format!("- chat line {i:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    append_codex_session_semantic_event(&mut tab, TranscriptEvent::agent(body));
    app.push_tab(MainTabKind::CodexSession(Box::new(tab)))
}

#[test]
fn interactive_session_single_pane_switch_and_side_focus_preserve_viewport() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (app_tx, log_tx) = test_channels();
    let dashboard_id = app.active_tab_id().expect("dashboard tab");
    let chat_id = seed_long_chat_tab(&mut app, &root, 80);

    let _ = render_to_buffer(&mut app, 120, 32);
    assert!(codex_session_tab_ref(&app, chat_id).follow_tail);

    // Scroll up from the tail so follow_tail is false.
    app.scroll_codex_session_by_id(chat_id, -15);
    let before_buffer = render_to_buffer(&mut app, 120, 32);
    let expected_scroll = codex_session_tab_ref(&app, chat_id).scroll;
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    assert!(expected_scroll > 0);
    let body_hit = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == chat_id)
        .copied()
        .expect("chat body hit");
    let expected_rows: Vec<String> = (body_hit.area.y..body_hit.area.bottom())
        .map(|y| buffer_row_text(&before_buffer, y, body_hit.area.x, body_hit.area.width))
        .collect();

    // Switch to Dashboard via tab strip click, then return via tab strip click.
    let dash_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == dashboard_id)
        .cloned()
        .expect("dashboard tab hit");
    let tab_y = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == dash_hit.pane_id)
        .expect("pane hit")
        .tab_strip
        .y;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            dash_hit.x_start,
            tab_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_buffer(&mut app, 120, 32);
    assert_eq!(app.active_tab_id(), Some(dashboard_id));

    let chat_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == chat_id)
        .cloned()
        .expect("chat tab hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            chat_hit.x_start,
            tab_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let after_click = render_to_buffer(&mut app, 120, 32);
    assert_eq!(app.active_tab_id(), Some(chat_id));
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, expected_scroll);
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    let after_click_rows: Vec<String> = (body_hit.area.y..body_hit.area.bottom())
        .map(|y| buffer_row_text(&after_click, y, body_hit.area.x, body_hit.area.width))
        .collect();
    assert_eq!(after_click_rows, expected_rows);

    // Switch away and back with Ctrl+Tab.
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_buffer(&mut app, 120, 32);
    assert_eq!(app.active_tab_id(), Some(dashboard_id));
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let after_ctrl_tab = render_to_buffer(&mut app, 120, 32);
    assert_eq!(app.active_tab_id(), Some(chat_id));
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, expected_scroll);
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    let after_ctrl_tab_rows: Vec<String> = (body_hit.area.y..body_hit.area.bottom())
        .map(|y| buffer_row_text(&after_ctrl_tab, y, body_hit.area.x, body_hit.area.width))
        .collect();
    assert_eq!(after_ctrl_tab_rows, expected_rows);

    // Toggle FocusPane::Side -> FocusPane::Main while scrolled near the bottom.
    let near_bottom = body_hit
        .row_count
        .saturating_sub(usize::from(body_hit.area.height))
        .saturating_sub(2);
    app.codex_session_tab_mut_by_id(chat_id).unwrap().scroll = near_bottom;
    app.codex_session_tab_mut_by_id(chat_id)
        .unwrap()
        .follow_tail = false;
    let _ = render_to_buffer(&mut app, 120, 32);

    app.focus_pane = FocusPane::Side;
    let _ = render_to_buffer(&mut app, 120, 32);
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, near_bottom);

    app.focus_pane = FocusPane::Main;
    let _ = render_to_buffer(&mut app, 120, 32);
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, near_bottom);
}

#[test]
fn interactive_session_split_pane_focus_click_and_scroll_preserve_viewport() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (app_tx, log_tx) = test_channels();
    // Open a non-Dashboard tab (Settings) in Pane 1 so focusing Pane 1 collapses the global
    // composer bar while Pane 2's unfocused Chat drops its embedded composer and grows taller.
    app.open_core_tab(MainView::Settings);
    let other_pane_tab_id = app.active_tab_id().expect("settings tab");
    let chat_id = seed_long_chat_tab(&mut app, &root, 60);
    let _ = render_to_buffer(&mut app, 140, 30);
    app.split_active_pane(PaneAxis::Horizontal);
    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.active_tab_id(), Some(chat_id));

    // Focused chat embeds the composer, so its transcript area is shorter.
    let _ = render_to_buffer(&mut app, 140, 30);
    let focused_hit = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == chat_id)
        .copied()
        .expect("focused chat hit");
    let focused_max = focused_hit
        .row_count
        .saturating_sub(usize::from(focused_hit.area.height));
    // Scroll just 2 rows above the bottom (within composer_height of max_scroll).
    let target_scroll = focused_max.saturating_sub(2);
    app.scroll_codex_session_by_id(chat_id, -2);
    let _ = render_to_buffer(&mut app, 140, 30);
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, target_scroll);
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);

    // Switch focus to Pane 1; unfocused chat pane grows taller (no embedded composer).
    app.activate_tab_by_id(other_pane_tab_id);
    let _ = render_to_buffer(&mut app, 140, 30);
    let unfocused_hit = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == chat_id)
        .copied()
        .expect("unfocused chat hit");
    assert!(
        unfocused_hit.area.height > focused_hit.area.height,
        "unfocused chat pane should grow taller without embedded composer"
    );
    let unfocused_max = unfocused_hit
        .row_count
        .saturating_sub(usize::from(unfocused_hit.area.height));
    assert!(
        target_scroll > unfocused_max,
        "target_scroll ({target_scroll}) must exceed taller pane max_scroll ({unfocused_max})"
    );
    // Non-destructive render clamping: rendered at unfocused_max, stored scroll & follow_tail preserved.
    assert_eq!(unfocused_hit.scroll, unfocused_max);
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, target_scroll);
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);

    // Clicking inside the unfocused chat transcript body (down + up) must focus it
    // WITHOUT flipping follow_tail = true or losing target_scroll.
    let click_x = unfocused_hit.area.x + 1;
    let click_y = unfocused_hit.area.y + 1;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), click_x, click_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), click_x, click_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_buffer(&mut app, 140, 30);
    assert_eq!(app.active_tab_id(), Some(chat_id));
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, target_scroll);

    // Now test tab strip click return as well.
    app.activate_tab_by_id(other_pane_tab_id);
    let _ = render_to_buffer(&mut app, 140, 30);
    let chat_tab_hit = app
        .layout
        .tab_hits
        .iter()
        .find(|hit| hit.id == chat_id)
        .cloned()
        .expect("chat tab strip hit");
    let chat_tab_y = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == chat_tab_hit.pane_id)
        .expect("chat pane hit")
        .tab_strip
        .y;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            chat_tab_hit.x_start,
            chat_tab_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_buffer(&mut app, 140, 30);
    assert_eq!(app.active_tab_id(), Some(chat_id));
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, target_scroll);

    // Manual scroll responsiveness while clamped on the taller unfocused pane:
    // the first scroll-up tick must move the visible top row immediately.
    app.activate_tab_by_id(other_pane_tab_id);
    let _ = render_to_buffer(&mut app, 140, 30);
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, target_scroll);
    app.scroll_codex_session_by_id(chat_id, -1);
    assert_eq!(
        codex_session_tab_ref(&app, chat_id).scroll,
        unfocused_max.saturating_sub(1),
        "first scroll-up tick on clamped pane must start from visible clamped top"
    );
}

#[test]
fn interactive_session_live_streaming_while_hidden_anchors_paused_and_follows_tail() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let dashboard_id = app.active_tab_id().expect("dashboard tab");
    let paused_id = seed_long_chat_tab(&mut app, &root, 60);
    let following_id = seed_long_chat_tab(&mut app, &root, 60);

    // Mark both as running.
    for id in [paused_id, following_id] {
        let tab = app.codex_session_tab_mut_by_id(id).unwrap();
        tab.status = CodexSessionStatus::Running;
        tab.active_turn_generation = Some(1);
    }

    // Pause `paused_id` in the middle, keep `following_id` following the tail.
    app.activate_tab_by_id(paused_id);
    let _ = render_to_buffer(&mut app, 120, 30);
    app.scroll_codex_session_by_id(paused_id, -20);
    let paused_before = render_to_buffer(&mut app, 120, 30);
    let paused_scroll = codex_session_tab_ref(&app, paused_id).scroll;
    assert!(!codex_session_tab_ref(&app, paused_id).follow_tail);
    let hit = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == paused_id)
        .copied()
        .expect("paused chat hit");
    let paused_top_before = buffer_row_text(&paused_before, hit.area.y, hit.area.x, hit.area.width);

    app.activate_tab_by_id(following_id);
    let _ = render_to_buffer(&mut app, 120, 30);
    assert!(codex_session_tab_ref(&app, following_id).follow_tail);

    // Switch to Dashboard and append new live output + complete turns while hidden.
    app.activate_tab_by_id(dashboard_id);
    let _ = render_to_buffer(&mut app, 120, 30);
    for id in [paused_id, following_id] {
        let tab = app.codex_session_tab_mut_by_id(id).unwrap();
        append_codex_session_semantic_event(
            tab,
            TranscriptEvent::agent("\n\n- new streamed tail line 999\n- final hidden line 1000"),
        );
        tab.status = CodexSessionStatus::Idle;
        tab.active_turn_generation = None;
    }

    // Returning to paused tab stays anchored on the exact pre-switch content.
    app.activate_tab_by_id(paused_id);
    let paused_after = render_to_buffer(&mut app, 120, 30);
    assert!(!codex_session_tab_ref(&app, paused_id).follow_tail);
    assert_eq!(codex_session_tab_ref(&app, paused_id).scroll, paused_scroll);
    let paused_top_after = buffer_row_text(&paused_after, hit.area.y, hit.area.x, hit.area.width);
    assert_eq!(paused_top_after, paused_top_before);

    // Returning to following tab shows the latest output at the tail.
    app.activate_tab_by_id(following_id);
    let following_after = buffer_to_text(&render_to_buffer(&mut app, 120, 30));
    assert!(codex_session_tab_ref(&app, following_id).follow_tail);
    assert!(
        following_after.contains("final hidden line 1000"),
        "following tab must remain at latest output: {following_after}"
    );
}

#[test]
fn interactive_session_first_turn_scroll_up_pins_section_when_multipage_history_publishes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let dashboard_id = app.active_tab_id().expect("dashboard tab");
    let chat_id = seed_long_chat_tab(&mut app, &root, 60);
    let session_id = codex_session_tab_ref(&app, chat_id).session_id;
    let log_path = codex_session_tab_ref(&app, chat_id)
        .markdown_log_path
        .clone();
    fs::create_dir_all(log_path.parent().unwrap()).unwrap();
    let record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Turn 1".into(),
        root.clone(),
        Some(log_path.clone()),
        vec![],
        vec![],
        chat_id,
    );
    app.interactive_sessions.push(InteractiveSessionRecord {
        id: session_id,
        ..record
    });

    // Render Turn 1 while history is still None, then scroll up near the start.
    let _ = render_to_buffer(&mut app, 120, 30);
    assert!(codex_session_tab_ref(&app, chat_id).history.is_none());
    app.scroll_codex_session_by_id(chat_id, -100);
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, 0);
    assert_eq!(
        codex_session_tab_ref(&app, chat_id).pending_section_pin,
        Some(0)
    );

    // Switch to Dashboard while Turn 1 persists a multi-page history (3 sections).
    app.activate_tab_by_id(dashboard_id);
    let _ = render_to_buffer(&mut app, 120, 30);

    // Build a real multi-page transcript on disk and publish the final section (as an unpinned
    // background read would have loaded).
    let mut encoded = String::new();
    for i in 0..3 {
        encoded.push_str(&encoded_transcript(&TranscriptEvent::agent(format!(
            "SECTION_{i}_MARKER\n{}",
            "x".repeat(70 * 1024)
        ))));
    }
    fs::write(&log_path, &encoded).unwrap();
    let size = fs::metadata(&log_path).unwrap().len();
    let unpinned_source = crate::tui::tasks::indexed_session_history(
        &log_path,
        &TranscriptFoldState::default(),
        false,
        Some(size),
        0,
        None,
    )
    .unwrap()
    .expect("indexed history");
    let section_count = unpinned_source
        .page_counts
        .get(&usize::MAX)
        .copied()
        .unwrap_or(1);
    assert!(section_count > 1, "fixture must span multiple sections");

    let req = uuid::Uuid::new_v4();
    let version = codex_session_tab_ref(&app, chat_id).semantic_transcript_version;
    app.codex_session_tab_mut_by_id(chat_id)
        .unwrap()
        .history_request = Some((req, version));
    app.publish_chat_history(req, chat_id, Ok((size, unpinned_source)));

    // Pinning must select section 0 (not the final section) and request section 0.
    assert_eq!(
        app.transcript_fold_states
            .get(&chat_id)
            .and_then(|s| s.section),
        Some(0),
        "scrolled-up Turn 1 must pin to section 0 instead of jumping to the final section"
    );
    assert!(
        codex_session_tab_ref(&app, chat_id).pending_section_reload,
        "wrong final section must schedule a reload of the pinned section"
    );
    assert!(
        codex_session_tab_ref(&app, chat_id)
            .history_request
            .is_some()
    );
}

#[tokio::test]
async fn interactive_session_with_images_retains_catalog_and_viewport_across_tab_switches_without_io()
 {
    let (_temp, root) = temp_root();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(tx.clone());
    app.icon_mode = IconMode::Unicode;
    app.images.mode = crate::tui::config::ModelImages::Blocks;
    let dashboard_id = app.active_tab_id().expect("dashboard tab");

    let mut png = io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(12, 12)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png_path = root.join("chart.png");
    fs::write(&png_path, png.into_inner()).unwrap();

    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Image session".into(),
        root.clone(),
        None,
        vec![],
        vec![],
        2,
    );
    let turn = record.push_running_turn(None, None);
    record.mark_turn_running(Some(turn), 1);
    save_interactive_session(&root, &record).unwrap();
    let image_store = crate::tui::image_history::ImageStore::turn(&root, record.id, turn, 1, None);
    let capture = image_store.markdown("reply".into(), "![chart](chart.png)");

    let mut tab = codex_session_stub("Images");
    tab.session_id = record.id;
    tab.cwd = root.clone();
    tab.state_dir = root.clone();
    tab.status = CodexSessionStatus::Idle;
    tab.active_turn_generation = None;
    let mut body = (1..=35)
        .map(|i| format!("- before image line {i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    body.push_str(&format!("\n\n{}\n\n", capture.text));
    body.push_str(
        &(1..=35)
            .map(|i| format!("- after image line {i:02}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    append_codex_session_semantic_event(&mut tab, TranscriptEvent::agent(body));
    for event in capture.events {
        append_codex_session_semantic_event(&mut tab, event);
    }
    let chat_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    app.interactive_sessions.push(record);

    // Cold path: first render enqueues background catalog/preview jobs without UI-thread disk I/O.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let _ = render_to_buffer(&mut app, 120, 30);
    }
    for _ in 0..8 {
        let buffer = {
            let _guard = super::super::guarded_fs::forbid_io();
            render_to_buffer(&mut app, 120, 30)
        };
        if text_position(&buffer, "▀").is_some() {
            break;
        }
        if let Ok(Some(msg)) = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {
            app.handle_tui_message_with_sender(msg, &tx);
        }
    }

    // Scroll up into the middle of the transcript (follow_tail = false).
    app.scroll_codex_session_by_id(chat_id, -20);
    let before = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_buffer(&mut app, 120, 30)
    };
    let expected_scroll = codex_session_tab_ref(&app, chat_id).scroll;
    assert!(expected_scroll > 0);
    let rebuilds_before = codex_session_tab_ref(&app, chat_id)
        .render_cache
        .as_ref()
        .expect("render cache")
        .rebuild_count;
    assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
    let body_hit = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == chat_id)
        .copied()
        .expect("body hit");
    let expected_rows: Vec<String> = (body_hit.area.y..body_hit.area.bottom())
        .map(|y| buffer_row_text(&before, y, body_hit.area.x, body_hit.area.width))
        .collect();

    // Warm path: switch to Dashboard and render multiple frames, then return — zero UI-thread I/O.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.activate_tab_by_id(dashboard_id);
        let _ = render_to_buffer(&mut app, 120, 30);
        let _ = render_to_buffer(&mut app, 120, 30);
        app.activate_tab_by_id(chat_id);
        let after = render_to_buffer(&mut app, 120, 30);
        assert!(!codex_session_tab_ref(&app, chat_id).follow_tail);
        assert_eq!(codex_session_tab_ref(&app, chat_id).scroll, expected_scroll);
        assert_eq!(
            codex_session_tab_ref(&app, chat_id)
                .render_cache
                .as_ref()
                .expect("render cache kept")
                .rebuild_count,
            rebuilds_before,
            "returning from Dashboard must reuse cached image layout without rebuilding"
        );
        let after_rows: Vec<String> = (body_hit.area.y..body_hit.area.bottom())
            .map(|y| buffer_row_text(&after, y, body_hit.area.x, body_hit.area.width))
            .collect();
        assert_eq!(after_rows, expected_rows);
    }

    // Also verify an ask_answer continuation tab retains its Scope::Session(_, Some(ask_key))
    // catalog across Dashboard switches without rebuilding render_cache or doing UI-thread I/O.
    let ask_answer = (1..=60)
        .map(|i| format!("- ask image session line {i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (ask_task_id, _) = write_completed_ask_task(&root, "ask", "Question", &ask_answer);
    app.continue_ask(ask_task_id);
    let ask_tab_id = app.active_tab_id().expect("ask tab");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let _ = render_to_buffer(&mut app, 120, 30);
    }
    for _ in 0..8 {
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let _ = render_to_buffer(&mut app, 120, 30);
        }
        let scope_loaded = codex_session_tab_ref(&app, ask_tab_id)
            .render_cache
            .as_ref()
            .is_some_and(|cache| !cache.placeholder && !cache.catalog_pending);
        if scope_loaded && !codex_session_tab_ref(&app, ask_tab_id).awaiting_validation() {
            break;
        }
        if let Ok(Some(msg)) = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {
            app.handle_tui_message_with_sender(msg, &tx);
        }
    }
    app.scroll_codex_session_by_id(ask_tab_id, -15);
    let ask_before = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_buffer(&mut app, 120, 30)
    };
    let ask_scroll = codex_session_tab_ref(&app, ask_tab_id).scroll;
    assert!(ask_scroll > 0);
    assert!(!codex_session_tab_ref(&app, ask_tab_id).follow_tail);
    let ask_rebuilds = codex_session_tab_ref(&app, ask_tab_id)
        .render_cache
        .as_ref()
        .expect("ask render cache")
        .rebuild_count;
    let ask_hit = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == ask_tab_id)
        .copied()
        .expect("ask body hit");
    let ask_expected_rows: Vec<String> = (ask_hit.area.y..ask_hit.area.bottom())
        .map(|y| buffer_row_text(&ask_before, y, ask_hit.area.x, ask_hit.area.width))
        .collect();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.activate_tab_by_id(dashboard_id);
        let _ = render_to_buffer(&mut app, 120, 30);
        let _ = render_to_buffer(&mut app, 120, 30);
        app.activate_tab_by_id(ask_tab_id);
        let ask_after = render_to_buffer(&mut app, 120, 30);
        assert!(!codex_session_tab_ref(&app, ask_tab_id).follow_tail);
        assert_eq!(codex_session_tab_ref(&app, ask_tab_id).scroll, ask_scroll);
        assert_eq!(
            codex_session_tab_ref(&app, ask_tab_id)
                .render_cache
                .as_ref()
                .expect("ask render cache kept")
                .rebuild_count,
            ask_rebuilds,
            "returning to ask_answer tab from Dashboard must retain catalog and reuse render_cache"
        );
        let ask_after_rows: Vec<String> = (ask_hit.area.y..ask_hit.area.bottom())
            .map(|y| buffer_row_text(&ask_after, y, ask_hit.area.x, ask_hit.area.width))
            .collect();
        assert_eq!(ask_after_rows, ask_expected_rows);
    }
}
