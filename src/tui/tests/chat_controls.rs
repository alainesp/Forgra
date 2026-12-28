use super::*;

#[test]
fn standalone_chat_card_favorites_toggle_with_mouse_and_keyboard_for_all_providers() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, _) = test_app_with_channels(root.clone());
        app.icon_mode = IconMode::Ascii;
        app.dashboard_max_age_hours = 1;
        app.dashboard_max_age_hours_config = Some(1);

        for status in [
            InteractiveSessionStatus::Running,
            InteractiveSessionStatus::Completed,
            InteractiveSessionStatus::Failed,
            InteractiveSessionStatus::Killed,
        ] {
            let record = persist_chat_record(
                &root,
                harness,
                &format!("{} {status:?}", harness.label()),
                status,
            );
            let session_id = record.id;
            let updated_at = record.updated_at;
            app.interactive_sessions = vec![record];
            app.selected_task_card = Some(TaskCardSelection::Session(session_id));
            app.error_message = None;
            app.status_message = None;

            let buffer = render_to_buffer(&mut app, 130, 30);
            let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
                matches!(
                    kind,
                    MainContentHitKind::DashboardCard(TaskCardSelection::Session(id))
                        if *id == session_id
                )
            });
            let favorite = dashboard_session_favorite_hit(
                &app,
                TaskDetailHitScope::Dashboard,
                session_id,
                false,
            );
            assert_eq!(favorite.area.y, card.area.y.saturating_add(1));
            assert_eq!(favorite.area.width, 1);
            assert_eq!(
                favorite.area.x,
                card.area
                    .x
                    .saturating_add(card.area.width)
                    .saturating_sub(3)
                    .saturating_sub(favorite.area.width)
            );
            assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "f");
            if status == InteractiveSessionStatus::Running {
                assert!(dashboard_action_hit_exists(
                    &app,
                    TaskCardSelection::Session(session_id),
                    DashboardCardAction::Abort
                ));
            } else {
                assert!(dashboard_action_hit_exists(
                    &app,
                    TaskCardSelection::Session(session_id),
                    DashboardCardAction::Cleanup
                ));
            }

            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                favorite.area.x,
                favorite.area.y,
            ));

            let stored: InteractiveSessionRecord =
                read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
            assert!(stored.favorite);
            assert_eq!(stored.updated_at, updated_at);
            assert!(
                app.interactive_sessions
                    .iter()
                    .find(|record| record.id == session_id)
                    .unwrap()
                    .favorite
            );

            let buffer = render_to_buffer(&mut app, 130, 30);
            let favorite = dashboard_session_favorite_hit(
                &app,
                TaskDetailHitScope::Dashboard,
                session_id,
                true,
            );
            assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "*");

            drive_core_tab_key(
                &mut app,
                MainView::Dashboard,
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
                &app_tx,
            );

            let stored: InteractiveSessionRecord =
                read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
            assert!(!stored.favorite);
            assert_eq!(stored.updated_at, updated_at);
            assert!(
                !app.interactive_sessions
                    .iter()
                    .find(|record| record.id == session_id)
                    .unwrap()
                    .favorite
            );
            assert_eq!(
                app.selected_task_card,
                Some(TaskCardSelection::Session(session_id))
            );
            assert!(app.error_message.is_none(), "{:?}", app.error_message);
        }
    }
}

#[test]
fn passive_window_displays_chat_favorites_but_rejects_toggles() {
    let (_temp, root) = temp_root();
    let plain = persist_chat_record(
        &root,
        InteractiveHarness::Codex,
        "passive plain",
        InteractiveSessionStatus::Completed,
    );
    let mut starred = persist_chat_record(
        &root,
        InteractiveHarness::Antigravity,
        "passive starred",
        InteractiveSessionStatus::Completed,
    );
    starred.favorite = true;
    save_interactive_session(&root, &starred).unwrap();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let (mut passive, app_tx, _) = test_app_with_channels(root.clone());
    assert!(!passive.owns_workspace());
    passive.icon_mode = IconMode::Ascii;
    passive.dashboard_max_age_hours = 1;
    passive.dashboard_max_age_hours_config = Some(1);

    let buffer = render_to_buffer(&mut passive, 180, 36);
    let plain_hit =
        dashboard_session_favorite_hit(&passive, TaskDetailHitScope::Dashboard, plain.id, false);
    let starred_hit =
        dashboard_session_favorite_hit(&passive, TaskDetailHitScope::Dashboard, starred.id, true);
    assert_eq!(buffer[(plain_hit.area.x, plain_hit.area.y)].symbol(), "f");
    assert_eq!(
        buffer[(starred_hit.area.x, starred_hit.area.y)].symbol(),
        "*"
    );

    passive.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        plain_hit.area.x,
        plain_hit.area.y,
    ));
    assert_passive_error(&passive);
    let stored_plain: InteractiveSessionRecord =
        read_json(interactive_session_metadata_path(&root, plain.id)).unwrap();
    assert!(!stored_plain.favorite);
    assert!(
        !passive
            .interactive_sessions
            .iter()
            .find(|record| record.id == plain.id)
            .unwrap()
            .favorite
    );

    passive.error_message = None;
    passive.selected_task_card = Some(TaskCardSelection::Session(starred.id));
    drive_core_tab_key(
        &mut passive,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_passive_error(&passive);
    let stored_starred: InteractiveSessionRecord =
        read_json(interactive_session_metadata_path(&root, starred.id)).unwrap();
    assert!(stored_starred.favorite);
    assert!(
        passive
            .interactive_sessions
            .iter()
            .find(|record| record.id == starred.id)
            .unwrap()
            .favorite
    );
}

#[test]
fn chat_fold_oversized_group_positions_header_at_top_and_excludes_later_messages() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut events = vec![TranscriptEvent::agent(chat_fold_agent_lines(
        "earlier line",
        5,
    ))];
    events.extend(
        (1..=32).map(|index| chat_fold_tool_event(&format!("read-{index}"), "read_file", "")),
    );
    events.push(TranscriptEvent::agent("later conversation message"));
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = events;
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 100, 24);

    click_chat_fold(&mut app, id, FoldId::Group(1));
    let buffer = render_to_buffer(&mut app, 100, 24);
    let area = chat_fold_body_area(&app, id);
    let height = usize::from(area.height);
    let range = chat_fold_range(&app, id, FoldId::Group(1));
    assert!(range.len() > height, "{range:?} {height}");
    assert_eq!(codex_session_tab_ref(&app, id).scroll, range.start);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("later conversation message"), "{text}");
    let top = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(top.contains("32 reads"), "{top}");
    let second = buffer_row_text(&buffer, area.y + 1, area.x, area.width);
    assert!(second.contains("read_file"), "{second}");
}

#[test]
fn copilot_cold_and_warm_repaint_and_typing_are_disk_free() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(InteractiveHarness::Copilot, InteractivePreset::Plan, 0);
    for _ in 0..2 {
        let _guard = super::super::guarded_fs::forbid_io();
        assert!(render_to_text(&mut app, 130, 35).contains("Copilot"));
        app.handle_key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(render_to_text(&mut app, 104, 32).contains("Copilot"));
    }
    assert_eq!(app.composer.prompt, "xx");
}

#[test]
fn copilot_chat_switches_model_without_carrying_effort_or_native_commands() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut chat = codex_session_stub("Copilot");
    chat.harness = InteractiveHarness::Copilot;
    chat.acp_settings = Some(serde_json::from_value(serde_json::json!({
        "provider":"copilot", "cwd":root, "session_id":"thread_stub",
        "copilot":{"read_only":true, "full_access":false, "pending":false},
        "config":[
            {"id":"model","category":"model","currentValue":"old","options":[
                {"value":"old"},{"value":"Custom.ID"},
                {"value":"blocked","_meta":{"copilotEnablement":"disabled"}}
            ]},
            {"id":"thought_level","category":"thought_level","currentValue":"high","options":[{"value":"high"}]}
        ],
        "commands":[{"name":"usage"}]
    })).unwrap());
    chat.acp_edits.effort = Some("high".into());
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Copilot;
    app.composer.focus = ComposerFocus::Prompt;
    app.focus_pane = FocusPane::Composer;
    let entries = app.composer_model_entries();
    assert!(entries.iter().any(|entry| entry.value == "Custom.ID"));
    assert!(!entries.iter().any(|entry| entry.value == "blocked"));
    app.composer.popover = Some(ComposerPopover::Model {
        value: "Custom.ID".into(),
        selected_preset: None,
        open_effort_after_selection: true,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let edits = &app.focused_acp_session().unwrap().acp_edits;
    assert_eq!(edits.model.as_deref(), Some("Custom.ID"));
    assert!(edits.effort.is_none());
    assert!(app.composer.popover.is_none());
    for _ in 0..2 {
        let _guard = super::super::guarded_fs::forbid_io();
        app.composer.set_prompt("/".into());
        let commands = app.composer_slash_command_matches();
        assert!(commands.iter().any(|command| command.name == "/model"));
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command.name.as_str(), "/effort" | "/usage"))
        );
        render_to_text(&mut app, 130, 35);
    }
}

#[test]
fn chat_effort_completion_and_drafts() {
    for harness in InteractiveHarness::all() {
        for preset in InteractivePreset::all() {
            let (_temp, root) = temp_root();
            let (mut app, tx, logs) = test_app_with_channels(root);
            app.captured_chat_launches = Some(Vec::new());
            app.open_chat_draft(harness, preset, 0);
            if harness == InteractiveHarness::Copilot {
                let mut model = crate::harness_catalog::HarnessModel::plain("fixture");
                model.efforts = vec!["low".into(), "high".into()];
                app.model_catalog
                    .harnesses
                    .entry(HarnessKind::Copilot)
                    .or_default()
                    .models = vec![model];
                app.composer.active_target_config_mut().model = Some("fixture".into());
            }
            app.cached_skill_names = vec!["effort".into(), "example".into()];
            let before = app.composer.active_target_config();
            let key = |app: &mut TuiApp, code| {
                app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                    .unwrap();
            };
            for _ in 0..2 {
                let _guard = super::super::guarded_fs::forbid_io();
                key(&mut app, KeyCode::Char('/'));
                key(&mut app, KeyCode::Char('e'));
                let matches = app.composer_slash_command_matches();
                assert_eq!(matches[0].name, "/effort");
                assert_eq!(matches[0].description, "Select reasoning effort");
                assert!(render_to_text(&mut app, 120, 36).contains("/effort"));
                key(&mut app, KeyCode::Enter);
                assert!(render_to_text(&mut app, 120, 36).contains("Effort"));
                key(&mut app, KeyCode::Esc);
                assert!(app.composer.prompt.is_empty());
            }
            app.composer.set_prompt("/ex".into());
            assert_eq!(app.composer_slash_command_matches()[0].name, "/exit");
            app.cached_skill_names.push("e".into());
            app.cached_claude_skills.push("e".into());
            app.composer.set_prompt("/e".into());
            // Review is a one-turn command. Its draft retains the persistent mode.
            let restricted =
                harness == InteractiveHarness::Claude && preset == InteractivePreset::Plan;
            assert_eq!(
                app.composer_slash_command_matches()[0].name,
                if restricted { "/effort" } else { "/e" }
            );
            app.composer.set_prompt("/ef".into());
            app.refresh_slash_completion(false);
            key(&mut app, KeyCode::Esc);
            assert!(app.composer.slash_completion.is_none());
            assert_eq!(app.composer.prompt, "/ef");
            app.refresh_slash_completion(false);
            key(&mut app, KeyCode::Tab);
            assert_eq!(app.composer.prompt, "/effort ");
            assert!(app.composer.popover.is_none());
            app.composer.clear_prompt();
            app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
                .unwrap();
            let draft = "high\n".repeat(40);
            app.handle_composer_paste_text(&format!("  /effort {draft}"));
            key(&mut app, KeyCode::Enter);
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::Effort { .. })
            ));
            key(&mut app, KeyCode::Esc);
            assert_eq!(app.composer.prompt, draft);
            assert_eq!(app.composer.collapsed_pastes[0].start, 0);
            assert_eq!(app.composer.image_attachments.len(), 1);
            assert_eq!(app.composer.active_target_config(), before);
            assert_eq!(app.composer.focus, ComposerFocus::Prompt);
            assert!(app.composer.prompt_history.is_empty());
            assert!(app.captured_chat_launches.unwrap().is_empty());
        }
    }
}

#[test]
fn chat_effort_codex_active_saves_custom_value() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let session = codex_session_stub("Codex");
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    app.composer.mode = ComposerMode::Interactive;
    app.composer.focus = ComposerFocus::Prompt;
    app.focus_pane = FocusPane::Composer;
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("/effort high".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert_eq!(app.composer.prompt, "high");
    app.handle_paste("custom-effort").unwrap();
    app.handle_key(enter, &tx, &logs).unwrap();
    assert_eq!(app.composer.prompt, "high");
    drop(app);
    let mut reopened = test_app(root);
    reopened.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    reopened.composer.set_prompt("/effort".into());
    reopened.handle_key(enter, &tx, &logs).unwrap();
    assert!(matches!(
        reopened.composer.popover,
        Some(ComposerPopover::Effort {
            ref value,
            selected_entry: Some(_),
        }) if value == "custom-effort"
    ));
}

#[test]
fn chat_model_drafts_keep_pastes_images_and_history() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(Vec::new());
        app.composer.set_prompt("/model".into());
        assert!(app.composer_slash_command_matches().is_empty());
        app.composer.clear_prompt();
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        app.cached_skill_names = vec!["model".into()];
        app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
            .unwrap();
        let before = app.composer.active_target_config();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        for _ in 0..2 {
            let _guard = super::super::guarded_fs::forbid_io();
            app.composer.set_prompt("/mod".into());
            app.refresh_slash_completion(false);
            let matches = app.composer_slash_command_matches();
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].description, "Select model and effort");
            assert!(render_to_text(&mut app, 120, 36).contains("/model"));
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(render_to_text(&mut app, 120, 36).contains("Model"));
            app.handle_key(esc, &tx, &logs).unwrap();
            assert!(app.composer.prompt.is_empty());
        }
        let draft = "explain this code\n".repeat(20);
        app.handle_composer_paste_text(&format!("  /model {draft}"));
        app.handle_key(enter, &tx, &logs).unwrap();
        assert!(matches!(
            app.composer.popover,
            Some(ComposerPopover::Model {
                open_effort_after_selection: true,
                ..
            })
        ));
        app.handle_key(esc, &tx, &logs).unwrap();
        assert_eq!(app.composer.prompt, draft);
        assert_eq!(app.composer.collapsed_pastes[0].start, 0);
        assert_eq!(app.composer.image_attachments.len(), 1);
        assert_eq!(app.composer.active_target_config(), before);
        assert_eq!(app.composer.focus, ComposerFocus::Prompt);
        assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
        assert!(app.composer.prompt_history.is_empty());
        assert!(app.captured_chat_launches.unwrap().is_empty());
    }
}

#[test]
fn chat_model_codex_defaults_cancellation_and_custom_values() {
    for (saved, default, index, confirmed) in [
        ("unsupported", Some("High"), 1, "high"),
        ("unsupported", None, 0, "low"),
        ("High", Some("low"), 1, "high"),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Review, 0);
        let mut catalog = app.model_catalog.harness(HarnessKind::Codex);
        catalog.models = vec![serde_json::from_value(json!({"value":"sample"})).unwrap()];
        let model = &mut catalog.models[0];
        model.efforts = vec!["low".into(), "high".into()];
        model.default_effort = default.map(str::to_owned);
        let target = app.composer.active_target_config_mut();
        target.model = Some(model.value.clone());
        target.effort = Some(saved.into());
        app.model_catalog
            .harnesses
            .insert(HarnessKind::Codex, catalog);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        for cancel in [true, false] {
            app.composer.set_prompt("/model".into());
            app.refresh_slash_completion(false);
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::Model {
                    selected_preset: Some(0),
                    ..
                })
            ));
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(matches!(
                app.composer.popover,
                Some(ComposerPopover::Effort { selected_entry: Some(i), .. }) if i == index
            ));
            let key = if cancel {
                KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
            } else {
                enter
            };
            app.handle_key(key, &tx, &logs).unwrap();
            assert_eq!(
                app.composer.active_target_config().effort.as_deref(),
                Some(if cancel { saved } else { confirmed })
            );
        }
        app.composer.set_prompt("/model".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        app.handle_key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        app.handle_paste("-custom").unwrap();
        app.handle_key(enter, &tx, &logs).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        let saved = load_tui_config(&root).0.composer;
        assert_eq!(
            saved.targets[&InteractiveHarness::Codex].model.as_deref(),
            Some("x-custom")
        );
        app.composer.set_prompt("/model".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        let Some(ComposerPopover::Model {
            selected_preset: Some(index),
            ..
        }) = app.composer.popover
        else {
            panic!("saved custom model should be selected");
        };
        assert_eq!(app.composer_model_entries()[index].value, "x-custom");
        render_to_text(&mut app, 120, 36);
        let hit = popover_hit(
            &app,
            |kind| matches!(kind, PopoverHitKind::ComposerModelPreset(i) if *i == index),
        );
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y,
            ),
            &tx,
            &logs,
        )
        .unwrap();
        for _ in 0..2 {
            let _guard = super::super::guarded_fs::forbid_io();
            assert!(render_to_text(&mut app, 120, 36).contains("Effort"));
        }
        app.handle_paste("custom-effort").unwrap();
        app.handle_key(enter, &tx, &logs).unwrap();
        drop(app);
        let mut reopened = test_app(root);
        reopened.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
        let target = reopened.composer.active_target_config();
        assert_eq!(target.model.as_deref(), Some("x-custom"));
        assert_eq!(target.effort.as_deref(), Some("custom-effort"));
        for replacement in ["pasted", "y"] {
            reopened.composer.set_prompt("/model".into());
            reopened.handle_key(enter, &tx, &logs).unwrap();
            if replacement == "y" {
                reopened
                    .handle_key(
                        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
                        &tx,
                        &logs,
                    )
                    .unwrap();
            } else {
                reopened.handle_paste(replacement).unwrap();
            }
            reopened.handle_key(enter, &tx, &logs).unwrap();
            assert_eq!(
                reopened.composer.active_target_config().model.as_deref(),
                Some(replacement)
            );
            reopened
                .handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
    }
}

#[test]
fn chat_modes_drafts_and_queued_turns_keep_their_own_mode() {
    for harness in InteractiveHarness::all() {
        for preset in InteractivePreset::all() {
            let (_temp, root) = writable_chat_root(harness);
            let (mut app, tx, logs) = test_app_with_channels(root.clone());
            app.captured_chat_launches = Some(Vec::new());
            app.cached_skill_names = vec!["plan".into(), "my-skill".into()];
            app.cached_claude_skills = vec!["my-skill".into()];
            let dashboard = app.active_pane_tab_id().unwrap();
            app.composer.set_prompt("/".into());
            let commands = app.composer_slash_command_matches();
            assert!(
                !commands
                    .iter()
                    .any(|c| matches!(c.kind, SlashCommandKind::ChatMode(_)))
            );
            assert!(commands.iter().any(|c| {
                c.name == format!("/{}-review", harness.id())
                    && c.description == format!("Start a fresh {} review", harness.label())
            }));
            app.composer.clear_prompt();
            app.open_chat_draft(harness, InteractivePreset::Review, 0);
            let id = app.active_pane_tab_id().unwrap();
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            let command = format!("/{}", preset.id());
            app.add_composer_png_attachment(composer_png_attachment("mode.png", 2, 1, 8))
                .unwrap();
            for _ in 0..2 {
                app.composer.set_prompt(command.clone());
                app.refresh_slash_completion(false);
                let suggestion = &app.composer_slash_command_matches()[0];
                assert!(
                    matches!(suggestion.kind, SlashCommandKind::ChatMode(mode) if mode == preset)
                );
                if preset == InteractivePreset::Review {
                    assert_eq!(suggestion.description, "Start a fresh review");
                }
                app.handle_key(enter, &tx, &logs).unwrap();
                if preset == InteractivePreset::Review {
                    assert!(app.review_picker.is_some());
                    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
                        .unwrap();
                    assert_eq!(app.composer.image_attachments.len(), 1);
                    assert!(app.composer.prompt.is_empty());
                    continue;
                }
                assert_eq!(app.composer.interactive_preset, preset);
                assert_eq!(app.composer.focus, ComposerFocus::Prompt);
                assert_eq!(app.composer.image_attachments.len(), 1);
                assert_eq!(app.composer.prompt_history.last(), Some(&command));
                assert!(app.composer.prompt.is_empty());
                assert!(app.interactive_sessions.is_empty());
            }
            assert_eq!(
                load_tui_config(&root).0.composer.interactive_preset,
                preset.persistent()
            );
            let input = format!("  {command} /my-skill inspect\nrouting\nnow");
            app.handle_composer_paste_text(&input);
            app.handle_key(enter, &tx, &logs).unwrap();
            let first = &app.captured_chat_launches.as_ref().unwrap()[0];
            assert_eq!(first.preset, preset);
            let restricted =
                harness == InteractiveHarness::Claude && preset != InteractivePreset::Default;
            assert_eq!(first.skill.as_deref(), (!restricted).then_some("my-skill"));
            assert!(first.prompt.contains("inspect\nrouting\nnow"));
            assert_eq!(first.prompt.contains("/my-skill"), restricted);
            assert_eq!(first.image_attachments.len(), 1);
            app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
            assert_eq!(app.composer.prompt_history.last(), Some(&input));
            app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
            assert_eq!(app.composer.prompt, input);
            app.composer.clear_prompt();
            let queued_modes = [InteractivePreset::Default, InteractivePreset::Plan];
            for mode in queued_modes {
                app.composer
                    .set_prompt(format!("/{} /exit literal", mode.id()));
                app.handle_key(enter, &tx, &logs).unwrap();
            }
            app.composer.set_prompt("/plan".into());
            app.handle_key(enter, &tx, &logs).unwrap();
            assert_eq!(
                app.focused_chat().unwrap().queued_turns.len(),
                queued_modes.len()
            );
            for (index, mode) in queued_modes.into_iter().enumerate() {
                let queued = &app.focused_chat().unwrap().queued_turns[index];
                assert_eq!(queued.preset, mode);
                assert!(queued.prompt.contains("/exit literal"));
                assert!(queued.skill.is_none());
            }
            app.activate_tab_by_id(dashboard);
            assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
            app.open_chat_draft(harness, InteractivePreset::Default, 0);
            app.composer.set_prompt("/review".into());
            app.handle_key(enter, &tx, &logs).unwrap();
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
            app.activate_tab_by_id(id);
            assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
            app.composer.targets.entry(harness).or_default().model = Some("older".into());
            app.persist_composer_config();
            app.activate_tab_by_id(dashboard);
            assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
            assert_eq!(
                load_tui_config(&root).0.composer.interactive_preset,
                InteractivePreset::Default
            );
        }
    }
}

#[test]
fn chat_modes_enter_sends_partial_skill_literally() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(Vec::new());
        app.cached_skill_names = vec!["inspect".into()];
        app.open_chat_draft(harness, InteractivePreset::Default, 0);
        app.cached_claude_skills = vec!["inspect".into()];
        app.handle_composer_paste_text("/plan /ins");
        if harness == InteractiveHarness::Claude {
            assert!(app.composer_slash_command_matches().is_empty());
        } else {
            assert!(app.composer.slash_completion.is_some());
            assert_eq!(app.composer_slash_command_matches()[0].name, "/inspect");
        }
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let launch = &app.captured_chat_launches.as_ref().unwrap()[0];
        assert_eq!(launch.preset, InteractivePreset::Plan);
        assert!(launch.skill.is_none());
        assert!(launch.prompt.contains("/ins"));
        assert!(!launch.prompt.contains("/inspect"));
    }
}

#[test]
fn chat_modes_click_scrolled_mode_and_skill_rows() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.cached_skill_names = (0..10).map(|i| format!("skill{i}")).collect();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    for (input, name) in [("/", "/review"), ("/review /", "/skill8")] {
        app.composer.set_prompt(input.into());
        app.refresh_slash_completion(false);
        let index = app
            .composer_slash_command_matches()
            .iter()
            .position(|command| command.name == name)
            .unwrap();
        assert!(index >= 6);
        for _ in 0..index {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
        let screen = render_to_text(&mut app, 120, 28);
        let hit = popover_hit(
            &app,
            |kind| matches!(kind, PopoverHitKind::ComposerSlashCommand(i) if *i == index),
        );
        assert!(
            screen
                .lines()
                .nth(hit.area.y as usize)
                .unwrap()
                .contains(name)
        );
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y,
            ),
            &tx,
            &logs,
        )
        .unwrap();
        assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
        if name == "/review" {
            assert!(app.review_picker.is_some());
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
        assert_eq!(app.composer.interactive_harness, InteractiveHarness::Codex);
    }
    assert_eq!(app.composer.prompt, "/review /skill8 ");
}

#[test]
fn chat_modes_skill_completion_preserves_prefix() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.cached_skill_names = vec!["my-skill".into()];
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    app.handle_composer_paste_text("  /rev");
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_eq!(app.composer.prompt, "  /review ");
    for click in [false, true] {
        app.composer.set_prompt("  /review  /my".into());
        app.refresh_slash_completion(false);
        assert_eq!(app.composer_slash_command_matches().len(), 1);
        if click {
            render_to_text(&mut app, 120, 28);
            let hit = popover_hit(&app, |kind| {
                matches!(kind, PopoverHitKind::ComposerSlashCommand(0))
            });
            app.handle_mouse_event_with_channels(
                mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    hit.area.x,
                    hit.area.y,
                ),
                &tx,
                &logs,
            )
            .unwrap();
        } else {
            app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
        assert_eq!(app.composer.prompt, "  /review  /my-skill ");
        assert_eq!(app.composer.cursor, app.composer.prompt.len());
        assert_eq!(
            composer_prompt_syntax_ranges(&app.composer.prompt, &[], &app.cached_skill_names, true)
                .len(),
            2
        );
    }
}

#[test]
fn copy_reply_header_and_click() {
    use crate::tui::{reply, tasks};
    use uuid::Uuid;
    for harness in InteractiveHarness::all() {
        let (_temp, root) = writable_chat_root(harness);
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.open_chat_draft(harness, InteractivePreset::Default, 0);
        let id = app.active_pane_tab_id().unwrap();
        let tab = app.codex_session_tab_mut_by_id(id).unwrap();
        tab.is_draft = false;
        tab.turn_generation = 1;
        let session = tab.session_id;
        let mut record =
            InteractiveSessionRecord::new(harness, "test".into(), root, None, vec![], vec![], id);
        record.id = session;
        let index = record.push_running_turn(None, None);
        record.mark_turn_running(Some(index), 1);
        record.turns[0].acp_launch = Some(codex_launch_options("ask"));
        record.mark_terminal(InteractiveSessionStatus::Completed);
        app.interactive_sessions.push(record);
        app.composer.set_prompt("keep".into());
        let request = Uuid::new_v4();
        app.codex_session_tab_mut_by_id(id).unwrap().reply_request = Some(request);
        let text = "  **Exact**\r\n";
        let _guard = crate::tui::guarded_fs::forbid_io();
        render_to_text(&mut app, 120, 30);
        assert!(app.layout.reply_hit.is_none());
        app.publish_reply(
            id,
            reply::ResolvedReply {
                request,
                session,
                generation: 1,
                ask: None,
                turn: Some((index, 1, None)),
                proposal: false,
                text: text.into(),
                images: None,
            },
        );
        for mode in [IconMode::Nerd, IconMode::Unicode, IconMode::Ascii] {
            app.icon_mode = mode;
            for width in [120, 121] {
                let buffer = render_to_buffer(&mut app, width, 30);
                let (_, _, area) = app.layout.reply_hit.unwrap_or_else(|| {
                    panic!(
                        "{harness:?} {mode:?} at {width} columns: {}",
                        buffer_to_text(&buffer)
                    )
                });
                let label = format!("{} Copy", tasks::copy_icon(mode));
                assert_eq!(buffer_row_text(&buffer, area.y, area.x, area.width), label);
                let focus = app.focus_pane;
                for x in [area.x, area.x + 1, area.right() - 1] {
                    let delayed = Uuid::new_v4();
                    app.pending_transcript_copy = Some(delayed);
                    app.handle_mouse_event_with_channels(
                        mouse(MouseEventKind::Down(MouseButton::Left), x, area.y),
                        &tx,
                        &logs,
                    )
                    .unwrap();
                    app.handle_tui_message(TuiMessage::TranscriptCopy(
                        delayed,
                        id,
                        Ok("stale".into()),
                    ));
                    assert_eq!(take_test_clipboard_text().as_deref(), Some(text));
                    assert_eq!(app.status_message.as_deref(), Some("Copied reply"));
                    assert_eq!(app.focus_pane, focus);
                    assert_eq!(app.composer.prompt, "keep");
                }
            }
        }
        let (_, _, area) = app.layout.reply_hit.unwrap();
        let click = mouse(MouseEventKind::Down(MouseButton::Left), area.x, area.y);
        set_test_clipboard_error(Some("offline".into()));
        app.handle_mouse_event(click);
        set_test_clipboard_error(None);
        assert!(
            app.error_message
                .as_deref()
                .unwrap()
                .contains("clipboard unavailable")
        );
        app.codex_session_tab_mut_by_id(id).unwrap().turn_generation += 1;
        app.handle_mouse_event(click);
        assert!(take_test_clipboard_text().is_none());
        render_to_text(&mut app, 90, 30);
        assert!(app.layout.reply_hit.is_none());
    }
}

#[test]
fn chat_header_context_follows_live_status_and_right_aligned_mode() {
    for harness in InteractiveHarness::all() {
        for preset in InteractivePreset::all() {
            let (_temp, root) = writable_chat_root(harness);
            let (mut app, tx, logs) = test_app_with_channels(root);
            app.captured_chat_launches = Some(Vec::new());
            app.open_chat_draft(harness, preset, 0);
            let id = app.active_pane_tab_id().unwrap();
            let buffer = render_to_buffer(&mut app, 120, 28);
            let area = app.layout.composer.unwrap();
            let header = buffer_row_text(&buffer, area.y, area.x, area.width);
            assert!(header.trim_start().starts_with(harness.label()), "{header}");
            assert!(!header.contains("Ctx"));
            assert_eq!(
                app.focused_chat().unwrap().title,
                format!("{} draft", harness.label())
            );
            app.composer.set_prompt(
                if preset == InteractivePreset::Review {
                    "/review initial"
                } else {
                    "initial"
                }
                .into(),
            );
            app.handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            let startup = render_to_text(&mut app, 120, 28);
            assert!(startup.contains("Working"), "{startup}");
            app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
            assert_eq!(app.focused_chat().unwrap().title, harness.label());
            let tab = app.codex_session_tab_mut_by_id(id).unwrap();
            tab.progress.context = Some(crate::agent_progress::Context {
                used: 95,
                capacity: Some(100),
            });
            let buffer = render_to_buffer(&mut app, 120, 28);
            let area = app.layout.composer.unwrap();
            let header = buffer_row_text(&buffer, area.y, area.x, area.width);
            assert!(header.contains("Ctx 95%  "), "{header}");
            assert!(app.tree.hit.is_none());
            assert!(!header.contains(" · "), "{header}");
            assert!(app.layout.progress_hits.is_empty());
            assert!(
                !app.palette_entries("")
                    .iter()
                    .any(|entry| entry.label == "Agent Progress")
            );
            assert!(
                !app.palette_entries("agent progress")
                    .iter()
                    .any(|entry| entry.label == "Agent Progress")
            );
            let (ctx_x, ctx_y) = text_position_in_row(&buffer, "Ctx 95%", area.y)
                .unwrap_or_else(|| panic!("missing context in {header}"));
            assert_eq!(ctx_y, area.y);
            assert_eq!(
                ctx_x + super::super::display_width("Ctx 95%") as u16,
                area.right() - 3
            );
            assert_eq!(buffer[(ctx_x, ctx_y)].fg, app.palette.error);
            let (working_x, status_y) = text_position_in_row(&buffer, " Working", area.y)
                .unwrap_or_else(|| panic!("missing status in {header}"));
            let status_x = working_x - 1;
            let status_width = 1 + super::super::display_width(" Working") as u16;
            assert_eq!(status_y, area.y);
            assert!(status_x < ctx_x, "{header}");
            assert!(
                buffer_row_text(&buffer, status_y, status_x, status_width).ends_with(" Working")
            );
            if preset != InteractivePreset::Default {
                let mode = preset.label();
                let (mode_x, mode_y) = text_position_in_row(&buffer, mode, area.y)
                    .unwrap_or_else(|| panic!("missing {mode} in {header}"));
                assert!(status_x + status_width < mode_x, "{header}");
                assert!(
                    mode_x + (super::super::display_width(mode) as u16) < ctx_x,
                    "{header}"
                );
                assert_eq!(buffer[(mode_x, mode_y)].fg, app.palette.renamed);
            }
            app.focus_pane = FocusPane::Main;
            app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), ctx_x, ctx_y));
            assert_eq!(app.focus_pane, FocusPane::Composer);
            assert_eq!(app.composer.focus, ComposerFocus::Prompt);
            assert!(app.progress_dialog.is_none());
            let buffer = render_to_buffer(&mut app, 32, 28);
            let area = app.layout.composer.unwrap();
            let header = buffer_row_text(&buffer, area.y, area.x, area.width);
            assert!(!header.contains("Ctx"), "{header}");
            assert!(app.layout.progress_hits.is_empty());
            assert!(app.progress_dialog.is_none());
        }
    }
}

#[test]
fn chat_modes_header_aligns_and_prioritizes_notice() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    app.seed_permission_preview(InteractiveHarness::Codex, InteractivePreset::Plan);
    let buffer = render_to_buffer(&mut app, 120, 28);
    let area = app.layout.composer.unwrap();
    let (x, y) = text_position_in_row(&buffer, "Plan", area.y).expect("right-aligned Plan label");
    assert_eq!(
        x + super::super::display_width("Plan / Ask the User") as u16,
        area.right(),
        "Plan is right-aligned"
    );
    assert_eq!(buffer[(x, y)].fg, app.palette.renamed);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert!(app.composer.popover.is_none());
    app.composer.set_prompt("draft".into());
    app.confirmation = Some((
        "Apply?".into(),
        ConfirmAction::ApplyFinal {
            task_id: uuid::Uuid::new_v4(),
        },
    ));
    let buffer = render_to_buffer(&mut app, 120, 28);
    let hit = app.layout.composer_dialog_notice_hit.unwrap();
    assert_eq!(hit.y, area.y);
    let (x, y) = text_position_in_row(&buffer, "Plan", area.y).expect("Plan remains visible");
    assert_eq!(buffer[(x, y)].fg, app.palette.renamed);
    assert_eq!(
        x + super::super::display_width("Plan / Ask the User") as u16,
        area.right()
    );
    assert!(hit.right() < x, "notice precedes the right-side mode label");
    assert!(
        app.layout
            .composer_control_hits
            .iter()
            .all(|control| control.x_end < hit.x || control.x_start >= hit.x + hit.width)
    );
    let buffer = render_to_buffer(&mut app, 28, 28);
    let area = app.layout.composer.unwrap();
    let hit = app.layout.composer_dialog_notice_hit.unwrap();
    assert_eq!(hit.right(), area.right());
    assert!(text_position_in_row(&buffer, "Plan", area.y).is_none());
    assert!(app.layout.composer_control_hits.is_empty());
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
    assert!(app.modal_dialog_reveal_override);
}

#[test]
fn muse_new_chat_targets_resolve_preset_pair_and_keep_explicit_choices() {
    for preset in InteractivePreset::all() {
        let (_temp, root) = temp_git_root();
        let mut app = test_app(root);
        app.open_chat_draft(InteractiveHarness::Muse, preset.persistent(), 0);
        let resolved = |app: &TuiApp| {
            let config =
                app.effective_composer_target_config(InteractiveHarness::Muse, preset.persistent());
            (config.model.clone(), config.effort.clone())
        };
        assert_eq!(
            resolved(&app),
            (Some("muse-ember-1.1".to_owned()), Some("max".to_owned())),
            "{preset:?} new Muse chat"
        );
        {
            let target = app
                .composer
                .targets
                .entry(InteractiveHarness::Muse)
                .or_default();
            target.model = Some("muse-wonder-1.0".to_owned());
            target.effort = Some("low".to_owned());
        }
        assert_eq!(
            resolved(&app),
            (Some("muse-wonder-1.0".to_owned()), Some("low".to_owned())),
            "{preset:?} explicit Muse chat target"
        );
        app.composer
            .targets
            .entry(InteractiveHarness::Muse)
            .or_default()
            .effort = None;
        assert_eq!(
            resolved(&app),
            (Some("muse-wonder-1.0".to_owned()), None),
            "{preset:?} model-only Muse chat target"
        );
        {
            let target = app
                .composer
                .targets
                .entry(InteractiveHarness::Muse)
                .or_default();
            target.model = None;
            target.effort = Some("low".to_owned());
        }
        assert_eq!(
            resolved(&app),
            (Some("muse-ember-1.1".to_owned()), Some("low".to_owned())),
            "{preset:?} effort-only Muse chat target"
        );
    }
}

#[test]
fn chat_header_orders_fields_for_every_provider_and_mode() {
    for harness in InteractiveHarness::all() {
        for preset in InteractivePreset::all() {
            let (_temp, root) = if preset == InteractivePreset::Review {
                temp_git_root()
            } else {
                temp_root()
            };
            let mut app = test_app(root);
            app.open_chat_draft(harness, preset.persistent(), 0);
            if preset == InteractivePreset::Review {
                app.composer.set_prompt("/review inspect".into());
            }
            let config = app.effective_composer_target_config(harness, preset.persistent());
            let unspecified = match harness {
                InteractiveHarness::Muse | InteractiveHarness::Claude => "Automatic",
                InteractiveHarness::Antigravity => "Auto",
                InteractiveHarness::OpenCode => "Default",
                InteractiveHarness::Copilot => "Select model",
                InteractiveHarness::Codex => "",
            };
            let model = super::super::model_label(config.model.as_deref().unwrap_or(unspecified));
            let effort = if harness == InteractiveHarness::Copilot {
                String::new()
            } else {
                config
                    .effort
                    .as_deref()
                    .filter(|effort| !is_default_acp_effort(harness.harness_kind(), effort))
                    .unwrap_or(unspecified)
                    .to_owned()
            };
            let speed = (harness == InteractiveHarness::Codex).then(|| {
                config
                    .codex_service_tier
                    .unwrap_or_else(|| app.composer_role_speed())
                    .display_label()
                    .to_owned()
            });
            let mut parts = vec![harness.label().to_owned()];
            if !model.is_empty() {
                parts.push(model.clone());
            }
            if !effort.is_empty() {
                parts.push(effort.clone());
            }
            parts.extend(speed.clone());
            let expected_left = format!(" {}", parts.join(" / "));
            let mode = match preset {
                InteractivePreset::Default => "",
                InteractivePreset::Plan => "Plan / ",
                InteractivePreset::Review => "Review / ",
            };
            let header_area = |app: &TuiApp| {
                let mut area = app.layout.composer.unwrap();
                if let Some(button) = app.tree.anchor {
                    area.width = button.x - area.x - 2;
                }
                area
            };
            {
                let _guard = super::super::guarded_fs::forbid_io();
                let buffer = render_to_buffer(&mut app, 180, 30);
                let area = header_area(&app);
                let header = buffer_row_text(&buffer, area.y, area.x, area.width);
                let loading = format!("{mode}Loading approvals…");
                assert_eq!(
                    header.strip_suffix(&loading).unwrap().trim_end(),
                    expected_left
                );
            }
            app.seed_permission_preview(harness, preset);
            let _guard = super::super::guarded_fs::forbid_io();
            let buffer = render_to_buffer(&mut app, 180, 30);
            let area = header_area(&app);
            let header = buffer_row_text(&buffer, area.y, area.x, area.width);
            assert_no_interactive_difficulty_labels(&header);
            let pending =
                if harness == InteractiveHarness::Muse && preset == InteractivePreset::Review {
                    "shell grant required · "
                } else if preset == InteractivePreset::Default
                    && matches!(
                        harness,
                        InteractiveHarness::OpenCode
                            | InteractiveHarness::Muse
                            | InteractiveHarness::Claude
                            | InteractiveHarness::Copilot
                    )
                {
                    "Git trust required · "
                } else {
                    ""
                };
            let label = format!("{mode}{pending}Ask the User");
            assert_eq!(
                header.strip_suffix(&label).map(str::trim_end),
                Some(expected_left.as_str()),
                "{harness:?} {preset:?}: {header}"
            );
            if preset != InteractivePreset::Default {
                let (mode_x, mode_y) =
                    text_position_in_row(&buffer, preset.label(), area.y).unwrap();
                assert_eq!(buffer[(mode_x, mode_y)].fg, app.palette.renamed);
                assert_eq!(
                    mode_x + super::super::display_width(&label) as u16,
                    area.right(),
                    "{harness:?} {preset:?}: {header}"
                );
            }
            assert!(!header.contains("Read-Only") && !header.contains("Ctx"));
            let controls = app
                .layout
                .composer_control_hits
                .iter()
                .map(|hit| hit.control)
                .collect::<Vec<_>>();
            let mut expected_controls = vec![ComposerChip::Target];
            if !model.is_empty() {
                expected_controls.push(ComposerChip::Model);
            }
            if !effort.is_empty() {
                expected_controls.push(ComposerChip::Effort);
            }
            if speed.is_some() {
                expected_controls.push(ComposerChip::Speed);
            }
            assert_eq!(controls, expected_controls, "{header}");
            assert!(app.layout.composer_control_hits.iter().all(|hit| {
                hit.y == area.y && hit.x_start >= area.x && hit.x_end < area.right()
            }));
        }
    }
}

#[test]
fn chat_header_ask_read_only_and_opencode_full_access_transition() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (id, _) = write_completed_ask_task(&root, "ask", "Question", "Answer");
        let store = ArtifactStore::open(&root, id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.steps[0].harness = Some(harness.harness_kind());
        store.replace_metadata(&metadata).unwrap();
        let mut app = test_app(root);
        app.continue_ask(id);
        let header = composer_header_line_text(&mut app, 180, 30);
        assert!(header.trim_end().ends_with("Read-Only"), "{header}");
        assert!(!header.contains("Full Access"), "{header}");
        app.set_chat_preset(InteractivePreset::Plan);
        let header = composer_header_line_text(&mut app, 180, 30);
        assert!(header.trim_end().ends_with("Plan / Read-Only"), "{header}");
        if harness != InteractiveHarness::OpenCode {
            continue;
        }
        let session = app.focused_chat().unwrap().session_id;
        let tab_id = app.active_pane_tab_id().unwrap();
        let index = app
            .update_interactive_session(session, |record| record.push_running_turn(None, None))
            .unwrap()
            .result;
        app.update_interactive_session(session, |record| {
            let turn = record
                .turns
                .iter_mut()
                .find(|turn| turn.index == index)
                .unwrap();
            turn.approval = Some(header_approval(ApprovalPolicy::FullAccess));
        });
        let tab = app.codex_session_tab_mut_by_id(tab_id).unwrap();
        tab.status = CodexSessionStatus::Running;
        tab.active_turn_index = Some(index);
        tab.turn_generation = 1;
        tab.active_turn_generation = Some(1);
        let header = running_chat_header_text(&mut app);
        assert!(header.trim_end().ends_with("Plan / Read-Only"), "{header}");
        let (persisted, mut receipt) = tokio::sync::oneshot::channel();
        app.handle_codex_session_event(tab_id, CodexSessionEvent::AcpLaunchStarted(persisted));
        receipt.try_recv().unwrap().unwrap();
        let header = running_chat_header_text(&mut app);
        assert!(
            header.trim_end().ends_with("Plan / Full Access"),
            "{header}"
        );
        assert!(!header.contains("Read-Only"), "{header}");

        // A pending turn is not the confirmed running turn yet.
        let pending = app
            .update_interactive_session(session, |record| {
                let index = record.push_pending_turn(None, None);
                record
                    .turns
                    .iter_mut()
                    .find(|turn| turn.index == index)
                    .unwrap()
                    .approval = Some(header_approval(ApprovalPolicy::FullAccess));
                index
            })
            .unwrap()
            .result;
        app.codex_session_tab_mut_by_id(tab_id)
            .unwrap()
            .active_turn_index = Some(pending);
        let header = running_chat_header_text(&mut app);
        assert!(header.trim_end().ends_with("Plan / Read-Only"), "{header}");

        // Another confirmed effective policy stays read-only for Ask.
        app.codex_session_tab_mut_by_id(tab_id)
            .unwrap()
            .active_turn_index = Some(index);
        app.update_interactive_session(session, |record| {
            record
                .turns
                .iter_mut()
                .find(|turn| turn.index == index)
                .unwrap()
                .approval = Some(header_approval(ApprovalPolicy::Auto));
        });
        let header = running_chat_header_text(&mut app);
        assert!(header.trim_end().ends_with("Plan / Read-Only"), "{header}");

        app.update_interactive_session(session, |record| {
            record
                .turns
                .iter_mut()
                .find(|turn| turn.index == index)
                .unwrap()
                .approval = Some(header_approval(ApprovalPolicy::FullAccess));
        });
        app.codex_session_tab_mut_by_id(tab_id).unwrap().status = CodexSessionStatus::Idle;
        let header = composer_header_line_text(&mut app, 180, 30);
        assert!(header.trim_end().ends_with("Plan / Read-Only"), "{header}");
    }
}

#[test]
fn chat_header_responsive_layout_preserves_priorities_and_recalculates_hits() {
    use crate::agent_progress::Context;

    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.set_side_panel_visible(false);
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let long_model = "custom-provider/super-long-model-name-that-should-elide-when-narrow";
    app.composer.active_target_config_mut().model = Some(long_model.into());
    app.composer.set_prompt("run".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let id = app.active_pane_tab_id().unwrap();
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::Approval(header_approval(ApprovalPolicy::FullAccess)),
    );
    app.codex_session_tab_mut_by_id(id)
        .unwrap()
        .progress
        .context = Some(Context {
        used: 42,
        capacity: Some(100),
    });

    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 200, 30);
            let area = app.layout.composer.unwrap();
            let header = buffer_row_text(&buffer, area.y, area.x, area.width);
            assert!(header.contains(long_model), "{header}");
            assert!(header.contains("Plan / Full Access"), "{header}");
            assert!(header.trim_end().ends_with("Ctx 42%"), "{header}");
            assert!(app.layout.progress_hits.is_empty());
            let (working_x, status_y) = text_position_in_row(&buffer, " Working", area.y)
                .unwrap_or_else(|| panic!("missing status in {header}"));
            let status_x = working_x - 1;
            let status_width = 1 + super::super::display_width(" Working") as u16;
            assert_eq!(status_y, area.y);
            assert!(
                buffer_row_text(&buffer, status_y, status_x, status_width).ends_with(" Working")
            );
            let (context_x, context_y) = text_position_in_row(&buffer, "Ctx 42%", area.y)
                .unwrap_or_else(|| panic!("missing context in {header}"));
            assert_eq!(context_y, area.y);
            assert_eq!(
                context_x + super::super::display_width("Ctx 42%") as u16,
                area.right()
            );
            assert!(status_x + status_width < context_x, "{header}");
        }
    }

    // Context is hidden before the full left header truncates.
    let context_min = (40..=220)
        .find(|width| {
            let buffer = render_to_buffer(&mut app, *width, 30);
            let area = app.layout.composer.unwrap();
            buffer_row_text(&buffer, area.y, area.x, area.width).ends_with("Ctx 42%")
        })
        .expect("context fits at a sufficient width");
    let buffer = render_to_buffer(&mut app, context_min, 30);
    let area = app.layout.composer.unwrap();
    let header = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(header.contains(long_model), "{header}");
    assert!(header.contains("Ctx 42%"), "{header}");
    let (context_x, context_y) = text_position_in_row(&buffer, "Ctx 42%", area.y)
        .unwrap_or_else(|| panic!("missing context in {header}"));
    assert_eq!(context_y, area.y);
    assert_eq!(
        context_x + super::super::display_width("Ctx 42%") as u16,
        area.right()
    );
    assert!(app.layout.progress_hits.is_empty());
    let buffer = render_to_buffer(&mut app, context_min - 1, 30);
    let area = app.layout.composer.unwrap();
    let header = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(header.contains(long_model), "{header}");
    assert!(header.contains("Plan / Full Access"), "{header}");
    assert!(!header.contains("Ctx"), "{header}");
    assert!(app.layout.progress_hits.is_empty());
    assert!(
        header
            .strip_suffix("Plan / Full Access")
            .expect("right-aligned mode and access")
            .trim_end()
            .chars()
            .last()
            .is_some_and(|icon| "◐◓◑◒".contains(icon)),
        "{header}"
    );

    // Narrow panes keep access and mode whole, elide the model, and keep hits exact.
    let buffer = render_to_buffer(&mut app, 60, 30);
    let area = app.layout.composer.unwrap();
    let header = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(header.contains("Codex"), "{header}");
    assert!(header.contains('…'), "{header}");
    assert!(header.contains("high"), "{header}");
    assert!(header.contains("Standard"), "{header}");
    assert!(
        header.trim_end().ends_with("Plan / Full Access"),
        "{header}"
    );
    assert!(!header.contains(" /  / "), "{header}");
    assert!(!header.trim_end().ends_with('/'), "{header}");
    assert!(!header.trim_start().starts_with('/'), "{header}");
    for hit in &app.layout.composer_control_hits {
        assert_eq!(hit.y, area.y);
        assert!(hit.x_start <= hit.x_end && hit.x_end < area.right());
        let label = buffer_row_text(&buffer, hit.y, hit.x_start, hit.x_end - hit.x_start + 1);
        assert!(!label.trim().is_empty(), "{hit:?}");
    }
    let effort_before = app
        .layout
        .composer_control_hits
        .iter()
        .find(|hit| hit.control == ComposerChip::Effort)
        .cloned()
        .unwrap();
    let buffer = render_to_buffer(&mut app, 45, 30);
    let area = app.layout.composer.unwrap();
    let header = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(
        header.trim_end().ends_with("Plan / Full Access"),
        "{header}"
    );
    assert!(
        !header.contains(" /  / ") && !header.trim_end().ends_with('/'),
        "{header}"
    );
    let effort_narrow = app
        .layout
        .composer_control_hits
        .iter()
        .find(|hit| hit.control == ComposerChip::Effort)
        .cloned()
        .unwrap();
    assert_ne!(effort_narrow.x_start, effort_before.x_start);
    let buffer = render_to_buffer(&mut app, context_min, 30);
    let area = app.layout.composer.unwrap();
    let header = buffer_row_text(&buffer, area.y, area.x, area.width);
    let (context_x, context_y) = text_position_in_row(&buffer, "Ctx 42%", area.y)
        .unwrap_or_else(|| panic!("missing restored context in {header}"));
    assert_eq!(context_y, area.y);
    assert_eq!(
        context_x + super::super::display_width("Ctx 42%") as u16,
        area.right()
    );
    assert!(app.layout.progress_hits.is_empty());
    assert!(
        !app.palette_entries("")
            .iter()
            .any(|entry| entry.label == "Agent Progress")
    );
    app.focus_pane = FocusPane::Main;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        context_x,
        context_y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert!(app.progress_dialog.is_none());
    let text = render_to_text(&mut app, context_min, 30);
    assert!(!text.contains("Agent Progress"), "{text}");

    // Dialog notices take priority over context and remaining controls.
    app.progress_dialog = None;
    app.confirmation = Some(("Apply?".into(), ConfirmAction::QuitAfterAbortAllTasks));
    let buffer = render_to_buffer(&mut app, 70, 30);
    let area = app.layout.composer.unwrap();
    let header = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(header.contains("Confirmation waiting"), "{header}");
    assert!(header.contains("Plan / Full Access"), "{header}");
    assert!(!header.contains("Ctx"), "{header}");
    let notice = app.layout.composer_dialog_notice_hit.unwrap();
    assert_eq!(notice.y, area.y);
    assert!(notice.right() < area.right());
    let (plan_x, _) = text_position_in_row(&buffer, "Plan", area.y).unwrap();
    assert!(notice.right() < plan_x, "{header}");
    assert_eq!(
        plan_x + super::super::display_width("Plan / Full Access") as u16,
        area.right(),
        "{header}"
    );
    assert!(app.layout.progress_hits.is_empty());
    assert!(
        app.layout
            .composer_control_hits
            .iter()
            .all(|hit| { hit.x_end < notice.x || hit.x_start >= notice.x + notice.width })
    );
}

#[test]
fn chat_header_plan_ready_fits_without_partial_labels_or_stale_hits() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.set_side_panel_visible(false);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let id = app.active_pane_tab_id().unwrap();
    app.composer.active_target_config_mut().model =
        Some("custom-provider/very-long-model-for-plan-ready".into());
    app.composer.set_prompt("draft".into());
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    let generation = tab.turn_generation;
    tab.proposal = Some(super::super::shell::PlanProposal::new(
        generation,
        "Plan".into(),
    ));
    assert!(app.plan_ready());
    let mut saw_hit = false;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [160u16, 80, 60, 48, 36, 28, 20, 14, 10] {
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, width, 30);
                let area = app.layout.composer.unwrap();
                let header = buffer_row_text(&buffer, area.y, area.x, area.width);
                assert!(!header.contains(" /  / "), "{width}: {header}");
                assert!(!header.trim_end().ends_with('/'), "{width}: {header}");
                assert!(!header.trim_start().starts_with('/'), "{width}: {header}");
                assert!(!header.trim_end().ends_with('|'), "{width}: {header}");
                if let Some((plan_id, plan_generation, hit)) = app.layout.plan_ready_hit {
                    saw_hit = true;
                    assert_eq!(plan_id, id);
                    assert_eq!(plan_generation, generation);
                    assert_eq!(hit.width, 10);
                    assert_eq!(hit.y, area.y);
                    assert!(hit.x + hit.width <= area.right(), "{width}: {hit:?}");
                    assert_eq!(
                        buffer_row_text(&buffer, hit.y, hit.x, hit.width),
                        "Plan ready"
                    );
                } else {
                    assert!(!header.contains("Plan ready"), "{width}: {header}");
                }
                assert!(app.layout.composer_control_hits.iter().all(|hit| {
                    hit.y == area.y && hit.x_start >= area.x && hit.x_end < area.right()
                }));
            }
        }
    }
    assert!(saw_hit);
    app.composer.set_prompt(String::new());
    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "a");
}

#[test]
fn chat_header_right_groups_order_spacing_and_repaint() {
    use crate::agent_progress::Context;

    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.set_side_panel_visible(false);
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    app.composer.set_prompt("run".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let id = app.active_pane_tab_id().unwrap();
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::Approval(header_approval(ApprovalPolicy::FullAccess)),
    );
    app.codex_session_tab_mut_by_id(id)
        .unwrap()
        .progress
        .context = Some(Context {
        used: 42,
        capacity: Some(100),
    });
    app.confirmation = Some(("Apply?".into(), ConfirmAction::QuitAfterAbortAllTasks));

    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    let _frame = super::super::override_tui_running_status_frame(0);
    let _guard = super::super::guarded_fs::forbid_io();
    let cold = render_to_buffer(&mut app, 200, 30);
    let warm = render_to_buffer(&mut app, 200, 30);
    let area = app.layout.composer.unwrap();
    let cold_header = buffer_row_text(&cold, area.y, area.x, area.width);
    let warm_header = buffer_row_text(&warm, area.y, area.x, area.width);
    assert_eq!(cold_header, warm_header);
    assert!(cold_header.contains("Plan / Full Access"), "{cold_header}");
    assert!(cold_header.trim_end().ends_with("Ctx 42%"), "{cold_header}");

    let min_width = (40..=220)
        .find(|width| {
            let buffer = render_to_buffer(&mut app, *width, 30);
            let area = app.layout.composer.unwrap();
            let header = buffer_row_text(&buffer, area.y, area.x, area.width);
            header.trim_end().ends_with("Ctx 42%")
                && header.contains("Plan / Full Access")
                && app.layout.composer_dialog_notice_hit.is_some()
        })
        .expect("all right-side groups fit at a sufficient width");

    let inspect = |app: &mut TuiApp, width: u16, expected_gap: u16| {
        let buffer = render_to_buffer(app, width, 30);
        let area = app.layout.composer.unwrap();
        let header = buffer_row_text(&buffer, area.y, area.x, area.width);
        assert!(header.contains("Plan / Full Access"), "{width}: {header}");
        assert!(header.trim_end().ends_with("Ctx 42%"), "{width}: {header}");
        let notice = app.layout.composer_dialog_notice_hit.expect("notice hit");
        assert_eq!(notice.y, area.y);
        assert_eq!(
            buffer_row_text(&buffer, notice.y, notice.x, notice.width),
            "[!] Confirmation waiting"
        );
        let (plan_x, plan_y) =
            text_position_in_row(&buffer, "Plan", area.y).expect("right-side Plan");
        assert_eq!(plan_y, area.y);
        assert_eq!(plan_x, notice.right() + expected_gap, "{width}: {header}");
        let right_group_end = plan_x + super::super::display_width("Plan / Full Access") as u16;
        assert!(app.layout.progress_hits.is_empty());
        let (context_x, context_y) = text_position_in_row(&buffer, "Ctx 42%", area.y)
            .unwrap_or_else(|| panic!("missing context in {header}"));
        assert_eq!(context_y, area.y);
        assert_eq!(
            context_x,
            right_group_end + expected_gap,
            "{width}: {header}"
        );
        assert_eq!(
            context_x + super::super::display_width("Ctx 42%") as u16,
            area.right()
        );
        for hit in &app.layout.composer_control_hits {
            assert_eq!(hit.y, area.y);
            assert!(hit.x_start >= area.x && hit.x_end < area.right());
            assert!(hit.x_end < notice.x, "{width}: {header}");
            let label = buffer_row_text(&buffer, hit.y, hit.x_start, hit.x_end - hit.x_start + 1);
            assert!(!label.trim().is_empty(), "{width}: {header}");
        }
    };
    inspect(&mut app, min_width, 1);
    inspect(&mut app, min_width + 4, 3);
}

#[test]
fn steering_wrapped_background_and_copy() {
    use super::super::{SelectableTextRange, render_selectable_text_body};
    use crate::acp::Delivery::*;
    let mut item = SteeringSubmission {
        id: uuid::Uuid::new_v4(),
        status: Pending,
        launch: codex_launch_options("provider prompt"),
        original: "edit".into(),
        fallback_turn: None,
        queued_before: 0,
        position: 0,
    };
    for (status, label) in [
        (Pending, "Steering"),
        (Dispatched, "Steering"),
        (Queued, "Queued"),
        (Unconfirmed, "Unconfirmed"),
        (NotSent, "Not sent"),
    ] {
        item.status = status;
        assert_eq!(item.event().body(), format!("{label} - edit"));
    }
    item.status = Accepted;
    item.launch.image_attachments = vec![
        HarnessImageAttachment {
            name: "one.png".into(),
            path: "one.png".into(),
            mime_type: "image/png".into(),
            width: 1,
            height: 1,
            size_bytes: 4,
        };
        2
    ];
    item.original.clear();
    assert_eq!(item.event().body(), "[2 image(s)]");
    item.original = "edit\n--api-key=abcdefghijk".into();
    assert_eq!(
        item.event().body(),
        "edit\n--api-key=[REDACTED] [2 image(s)]"
    );
    let events = [
        codex_session_prompt_marker_event(1, "abcdefghijk").unwrap(),
        codex_session_answer_marker_event(1, "yes").unwrap(),
        item.event(),
        TranscriptEvent::agent("reply"),
    ];
    let _guard = super::super::guarded_fs::forbid_io();
    for palette in [
        ThemePalette::default(),
        ThemePalette::dark(),
        ThemePalette::light(),
        ThemePalette::high_contrast(),
        ThemePalette {
            accent: Color::Indexed(37),
            composer_bg: Color::Rgb(1, 2, 3),
            ..Default::default()
        },
    ] {
        for (icon_mode, marker) in [
            (IconMode::Ascii, "->"),
            (IconMode::Unicode, "↪"),
            (IconMode::Nerd, "↪"),
        ] {
            for width in [8, 40] {
                let text = render_semantic_transcript_with_options(
                    &events,
                    &TranscriptFoldState::default(),
                    palette,
                    SemanticTranscriptRenderOptions {
                        icon_mode,
                        ..Default::default()
                    },
                );
                assert_eq!(text.text.lines[4].spans[0].style.fg, Some(palette.accent));
                let body = text.selectable_body(width);
                let (anchor, focus) = body.select_all_positions().unwrap();
                let range = SelectableTextRange { anchor, focus };
                assert_eq!(
                    body.selected_text(range).unwrap().trim_end(),
                    format!(
                        "> abcdefghijk\n\n> yes\n\n{marker} edit\n--api-key=[REDACTED] [2 image(s)]\n\nreply"
                    )
                );
                let mut terminal = Terminal::new(TestBackend::new(width as u16, 24)).unwrap();
                let bg = user_message_background(palette.composer_bg);
                for selection in [None, Some(range)] {
                    terminal
                        .draw(|frame| {
                            render_selectable_text_body(
                                frame,
                                frame.area(),
                                &body,
                                0,
                                selection,
                                palette,
                            )
                        })
                        .unwrap();
                    let buffer = terminal.backend().buffer();
                    for (y, row) in body.rows.iter().enumerate() {
                        if row.text == "reply" || row.text.is_empty() {
                            assert_ne!(buffer[(width as u16 - 1, y as u16)].bg, bg);
                        } else {
                            assert_eq!(
                                buffer[(0, y as u16)].bg,
                                if selection.is_some() {
                                    palette.selection_bg
                                } else {
                                    bg
                                }
                            );
                            assert_eq!(
                                buffer[(width as u16 - 1, y as u16)].bg,
                                if selection.is_some() && row.display_width == width {
                                    palette.selection_bg
                                } else {
                                    bg
                                }
                            );
                        }
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn steering_correlates_reversed_replies_and_orders_the_fallback() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("interrupt-me".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    while app.focused_chat().unwrap().pending_first_send.is_some() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    for (prompt, queue) in [
        ("before", true),
        ("hold-first", false),
        ("after", true),
        ("second\nline", false),
    ] {
        app.composer.set_prompt(prompt.into());
        app.handle_key(
            if queue {
                KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)
            } else {
                enter
            },
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
    }
    assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 2);
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let turns = &app.interactive_sessions[0].turns;
    assert_eq!(turns.len(), 4);
    assert_eq!(turns[0].steering[0].status, crate::acp::Delivery::Queued);
    assert_eq!(turns[0].steering[1].status, crate::acp::Delivery::Accepted);
    let restored = load_interactive_sessions(&root).unwrap();
    let mut replay = Vec::new();
    restored[0].turns[0].insert_steering(&mut replay, 0);
    let live = app
        .focused_chat()
        .unwrap()
        .semantic_transcript
        .iter()
        .filter(|event| is_steering_event(event))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(live, replay);
    let rendered = fully_expanded_semantic_transcript_text(&live);
    assert!(rendered.contains("> Queued - hold-first"), "{rendered}");
    assert!(rendered.contains("↪ second\nline"), "{rendered}");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for (mode, marker) in [(IconMode::Ascii, "->"), (IconMode::Unicode, "↪")] {
            app.icon_mode = mode;
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 120, 60);
                let (x, y) = buffer_fragment_position(&buffer, &format!("{marker} second"), marker);
                let padding = " ".repeat(UnicodeWidthStr::width(marker) + 1);
                let expected = format!("{padding}line");
                assert_eq!(
                    buffer_row_text(&buffer, y + 1, x, expected.len() as u16),
                    expected
                );
            }
        }
    }
    let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    let requests = log
        .lines()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
        .collect::<Vec<_>>();
    let steers = requests
        .iter()
        .filter(|v| v["method"] == "turn/steer")
        .collect::<Vec<_>>();
    assert_eq!(steers.len(), 2);
    assert_eq!(steers[0]["params"]["expectedTurnId"], "reply");
    assert_eq!(steers[0]["params"]["input"][0]["text"], "hold-first");
    assert_eq!(steers[1]["params"]["input"][0]["text"], "second\nline");
    let starts = requests
        .iter()
        .filter(|v| v["method"] == "turn/start")
        .collect::<Vec<_>>();
    for (r, prompt) in starts
        .iter()
        .zip(["interrupt-me", "before", "hold-first", "after"])
    {
        assert!(
            r["params"]["input"][0]["text"]
                .as_str()
                .unwrap()
                .contains(prompt),
            "{log}"
        );
    }
}

#[tokio::test]
async fn steering_disconnect_after_completion_keeps_the_queue() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("interrupt-me".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    while app.focused_chat().unwrap().pending_first_send.is_some() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    app.submit_focused_codex_session_turn(codex_launch_options("next"), &tx);
    app.composer.set_prompt("complete-and-close".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let turns = &app.interactive_sessions[0].turns;
    assert_eq!(turns.len(), 2);
    assert_eq!(
        turns[0].steering[0].status,
        crate::acp::Delivery::Unconfirmed
    );
    assert_eq!(turns[0].reply, Some(crate::tui::ReplyMarker::Empty {}));
    assert_eq!(turns[1].status, InteractiveSessionTurnStatus::Completed);
}

#[test]
fn steering_interruption_reopens_image_only_as_a_new_codex_draft() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("initial".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.base_dir = root.join("nested");
    fs::create_dir_all(&app.base_dir).unwrap();
    let tab = app.focused_chat().unwrap();
    let generation = tab.turn_generation;
    push_codex_session_semantic_event(
        &tab.output_buffer,
        generation,
        TranscriptEvent::agent("before"),
    );
    let empty = TranscriptEvent::tool_output(Some("command-start".into()), None, String::new());
    push_codex_session_semantic_event(&tab.output_buffer, generation, empty.clone());
    let image = composer_png_attachment("sample.png", 1, 1, 4);
    app.add_composer_png_attachment(image).unwrap();
    app.handle_key(enter, &tx, &logs).unwrap();
    let record = &app.interactive_sessions[0];
    let session = record.id;
    let path = record.transcript_path.clone().unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut skill = codex_launch_options("");
    skill.skill = Some("inspect".into());
    let source = [
        launch_prompt_marker(generation, &skill).unwrap(),
        TranscriptEvent::agent("before"),
        empty,
        TranscriptEvent::agent("after"),
    ]
    .iter()
    .map(|event| crate::artifacts::encode_transcript_event(event).unwrap())
    .collect::<String>();
    fs::write(&path, source).unwrap();
    let (saved, _) = tokio::sync::oneshot::channel();
    let submission = record.turns[0].steering[0].id;
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::Delivery {
            session,
            id: submission,
            status: crate::acp::Delivery::Dispatched,
            saved,
        },
    );
    drop(app);
    recover_running_interactive_sessions_on_startup(&root).unwrap();
    // Exercise opening the transcript file independently of an auto-restored chat.
    save_tui_state(&root, TuiState::default()).unwrap();
    let mut app = test_app(root.clone());
    app.push_tab(MainTabKind::File(read_only_file_tab(&root, path, 0, 0)));
    let mut stale = load_interactive_sessions(&root).unwrap();
    stale[0].turns[0].steering[0].status = crate::acp::Delivery::Pending;
    app.publish_session_snapshot(stale);
    app.publish_session_snapshot(load_interactive_sessions(&root).unwrap());
    app.open_interactive_session_card(session);
    let MainTabKind::File(file) = &app.active_pane_tab().unwrap().kind else {
        panic!("missing transcript");
    };
    let FileContent::Text(lines) = &file.content else {
        panic!("missing transcript text");
    };
    let text = lines.join("\n");
    assert_eq!(text.matches("Unconfirmed").count(), 1);
    assert!(text.find("command-start").unwrap() < text.find("Unconfirmed").unwrap());
    assert!(text.find("Unconfirmed").unwrap() < text.find("after").unwrap());
    assert_eq!(
        app.interactive_sessions[0].turns[0].steering[0].status,
        crate::acp::Delivery::Unconfirmed
    );
    assert!(matches!(
        app.active_pane_tab().map(|t| &t.kind),
        Some(MainTabKind::File(_))
    ));
    app.handle_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
        &tx,
        &logs,
    )
    .unwrap();
    app.handle_key(enter, &tx, &logs).unwrap();
    let draft = app.focused_chat().expect("new draft");
    assert!(draft.is_draft);
    assert_eq!(draft.cwd, root);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert!(app.composer.prompt.is_empty());
    assert!(
        app.status_message
            .unwrap()
            .contains("without previous conversation")
    );
}

#[test]
fn steering_resolution_failure_persists_recoverable_input() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("initial".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.composer.set_prompt("keep me".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    let tab = app.focused_chat().unwrap();
    let turn_index = tab.active_turn_index.unwrap();
    let metadata = interactive_session_metadata_path(&root, tab.session_id);
    let fail_once = std::sync::atomic::AtomicBool::new(true);
    let _fault = set_before_persist_fault_hook(move |path| {
        if path == metadata.as_std_path()
            && fail_once.swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            anyhow::bail!("steering write failed");
        }
        Ok(())
    });
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::Finished {
            proposal: None,
            terminal: Box::new(InteractiveSessionTerminalResult::successful(
                codex_session_tab_ref(&app, id).session_id,
                turn_index,
                codex_session_tab_ref(&app, id).turn_generation,
                None,
                OffsetDateTime::now_utc(),
                StepUsageMetrics::default(),
                Vec::new(),
            )),
        },
    );
    let records = load_interactive_sessions(&root).unwrap();
    assert_eq!(records[0].status, InteractiveSessionStatus::Failed);
    let item = &records[0].turns[0].steering[0];
    assert_eq!(item.status, crate::acp::Delivery::NotSent);
    assert_eq!(item.original, "keep me");

    app.codex_session_tab_mut_by_id(id).unwrap().transcript_only = true;
    app.sync_chat_composer();
    assert!(app.handle_recovery_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)));
    assert!(app.handle_recovery_key(enter));
    assert!(app.focused_chat().unwrap().is_draft);
    assert_eq!(app.composer.prompt, "keep me");
    assert!(app.chat_composer.as_ref().unwrap().1.prompt.is_empty());
}

#[test]
fn steering_survives_stop_and_picker_protects_draft() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = writable_chat_root(harness);
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(Vec::new());
        app.open_chat_draft(harness, InteractivePreset::Review, 0);
        let id = app.active_pane_tab_id().unwrap();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let recover = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
        app.composer.set_prompt("initial".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
        app.composer.set_prompt("explicit".into());
        for width in [32, 50, 100] {
            let text = render_to_text(&mut app, width, 24);
            let composer = app.layout.composer.unwrap();
            assert_eq!(app.layout.codex_composer_control_hits.len(), 1);
            assert_eq!(
                app.layout.codex_composer_control_hits[0].area.right(),
                composer.right()
            );
            assert!(
                !text
                    .lines()
                    .nth(composer.y as usize + 1)
                    .unwrap()
                    .contains("Queue")
            );
        }
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            &tx,
            &logs,
        )
        .unwrap();
        assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);
        if harness == InteractiveHarness::Antigravity {
            app.handle_codex_session_event(
                id,
                CodexSessionEvent::AcpOpened {
                    session: crate::acp::Session {
                        provider: Some(HarnessKind::Antigravity),
                        session_id: "test".into(),
                        cwd: app.state_dir.clone(),
                        config: serde_json::json!([
                            {"id":"model","currentValue":"example"},
                            {"id":"thought_level","currentValue":"high"}
                        ]),
                        commands: Default::default(),
                        images: None,
                        copilot: None,
                        writable_agent: None,
                        last_session_usd: None,
                        opencode_context: None,
                        completed_compaction_ids: Default::default(),
                    },
                },
            );
        }
        app.composer.set_prompt("recover me".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        if harness == InteractiveHarness::Claude {
            assert!(app.interactive_sessions[0].turns[0].steering.is_empty());
            assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 2);
            continue;
        }
        assert_eq!(app.interactive_sessions[0].turns[0].steering.len(), 1);
        if harness == InteractiveHarness::Antigravity {
            let saved = &app.interactive_sessions[0].turns[0].steering[0]
                .launch
                .harness_options;
            assert_eq!(saved.model.as_deref(), Some("example"));
            assert!(saved.effort.as_ref().unwrap().eq_ignore_ascii_case("high"));
        }
        // Setup can fail after the queued fallback is marked running.
        use crate::acp::Delivery;
        for (status, expected) in [
            (Delivery::Queued, Delivery::NotSent),
            (Delivery::Dispatched, Delivery::Unconfirmed),
        ] {
            let mut record = app.interactive_sessions[0].clone();
            record.turns[0].status = InteractiveSessionTurnStatus::Completed;
            record.turns[0].steering[0].status = status;
            record.turns[0].steering[0].fallback_turn = Some(record.turns[1].index);
            record.turns[1].status = InteractiveSessionTurnStatus::Running;
            record.turns[1].turn_generation = Some(2);
            record.turns[1].acp_launch = Some(record.turns[0].steering[0].launch.clone());
            assert_eq!(record.last_replay().unwrap().prompt, "initial");
            record.mark_terminal(InteractiveSessionStatus::Failed);
            assert_eq!(record.turns[0].steering[0].status, expected);
        }
        app.handle_codex_session_event(id, CodexSessionEvent::Stopped);
        assert_eq!(app.interactive_sessions[0].turns.len(), 1);
        assert_eq!(
            app.interactive_sessions[0].turns[0].steering[0].status,
            crate::acp::Delivery::NotSent
        );
        app.composer.set_prompt("draft".into());
        app.handle_key(recover, &tx, &logs).unwrap();
        app.handle_key(enter, &tx, &logs).unwrap();
        assert_eq!(app.composer.prompt, "draft");
        app.composer.clear_prompt();
        app.handle_key(recover, &tx, &logs).unwrap();
        app.handle_key(enter, &tx, &logs).unwrap();
        assert_eq!(app.composer.prompt, "recover me");
        app.composer.clear_prompt();
        app.handle_key(recover, &tx, &logs).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        app.handle_key(enter, &tx, &logs).unwrap();
        assert_eq!(app.composer.prompt, "explicit");
    }
}

#[tokio::test]
async fn queued_chat_speed_and_model_are_sent_together_on_resume_and_turn_start() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut first = codex_launch_options("first");
    first.preset = InteractivePreset::Plan;
    first.harness_options.effort = Some("medium".into());
    first.harness_options.model = Some("old".into());
    app.open_native_chat(InteractiveHarness::Codex, first, &tx, None);
    let tab = app.active_tab_id().unwrap();
    let mut next = codex_launch_options("second");
    next.preset = InteractivePreset::Default;
    next.harness_options.effort = Some("xhigh".into());
    next.harness_options.model = Some("new".into());
    next.harness_options.codex_service_tier = Some(CodexServiceTierOverride::UltraFast);
    assert!(app.submit_focused_codex_session_turn(next, &tx));
    while codex_session_tab_ref(&app, tab).status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    let requests: Vec<serde_json::Value> = log
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|request| {
            matches!(
                request["method"].as_str(),
                Some("thread/start" | "thread/resume" | "turn/start")
            )
        })
        .collect();
    assert_eq!(requests.len(), 4, "{log}");
    assert_eq!(requests[2]["method"], "thread/resume");
    for (index, request) in requests.iter().enumerate() {
        let params = &request["params"];
        assert_eq!(params["model"], if index < 2 { "old" } else { "new" });
        assert!(params.get("reasoningEffort").is_none());
        let effort = if index < 2 { "medium" } else { "xhigh" };
        if index % 2 == 0 {
            assert_eq!(params["config"]["model_reasoning_effort"], effort);
        } else {
            assert_eq!(request["method"], "turn/start");
            assert!(params.get("config").is_none());
            let mode = &params["collaborationMode"];
            assert_eq!(mode["mode"], if index == 1 { "plan" } else { "default" });
            assert_eq!(params["effort"], effort);
            assert_eq!(mode["settings"]["reasoning_effort"], params["effort"]);
            assert_eq!(mode["settings"]["model"], params["model"]);
        }
        let speed = if index < 2 {
            json!(null)
        } else {
            json!("ultrafast")
        };
        assert_eq!(params.get("serviceTier"), Some(&speed));
    }
}
#[test]
fn standalone_chat_preset_launches_keep_inherited_selections_unset() {
    use InteractiveHarness::*;
    use InteractivePreset::{Default, Plan, Review};
    let astra = "gpt-6.3-astra";
    let flash = "opencode-go/deepseek-v4.1-flash";
    let helium = "Gemini Helium";
    let hydrogen = "Gemini Hydrogen";
    let neon = "Gemini Neon";
    for (harness, preset, expected) in [
        (
            Codex,
            "quality",
            [(astra, "medium"), (astra, "high"), (astra, "high")],
        ),
        (
            Codex,
            "balance",
            [(astra, "low"), (astra, "high"), (astra, "medium")],
        ),
        (
            Codex,
            "cheap",
            [("gpt-6-luna", "high"), (astra, "low"), (astra, "low")],
        ),
        (
            Antigravity,
            "quality",
            [(hydrogen, "High"), (neon, "XHigh"), (neon, "XHigh")],
        ),
        (
            Antigravity,
            "balance",
            [(helium, "High"), (neon, "XHigh"), (hydrogen, "High")],
        ),
        (
            Antigravity,
            "cheap",
            [(helium, "Medium"), (hydrogen, "High"), (helium, "High")],
        ),
        (OpenCode, "quality", [(flash, "max"); 3]),
        (
            OpenCode,
            "balance",
            [(flash, "high"), (flash, "max"), (flash, "high")],
        ),
        (
            OpenCode,
            "cheap",
            [(flash, "low"), (flash, "high"), (flash, "high")],
        ),
    ] {
        let (_temp, root) = writable_chat_root(harness);
        write_tui_config(
            &root,
            &serde_json::json!({"onboarding":{"model_preset":preset}}).to_string(),
        );
        for (mode, (model, effort)) in [Default, Plan, Review].into_iter().zip(expected) {
            let (mut app, tx, logs) = test_app_with_channels(root.clone());
            app.captured_chat_launches = Some(Vec::new());
            app.open_chat_draft(harness, if mode == Review { Plan } else { mode }, 0);
            app.composer.set_prompt(
                if mode == Review {
                    "/review initial"
                } else {
                    "initial"
                }
                .into(),
            );
            app.handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            let launches = app.captured_chat_launches.as_ref().unwrap();
            assert_eq!(
                launches.len(),
                1,
                "{harness:?} {preset} {mode:?} {:?}",
                app.error_message
            );
            let launch = &launches[0];
            assert_eq!(launch.preset, mode);
            assert_eq!(
                (
                    launch.harness_options.model.as_deref(),
                    launch.harness_options.effort.as_deref()
                ),
                (Some(model), Some(effort)),
                "{harness:?} {preset} {mode:?}"
            );
            if let Some(raw) = &launch.selections {
                assert!(raw.model.is_none() && raw.effort.is_none());
            }
        }
    }
}
