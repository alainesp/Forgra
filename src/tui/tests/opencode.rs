use super::*;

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
            model_id: "opencode/deepseek-v4.1-flash-free".into(),
        })
    );

    drop(app);
    let mut reopened = test_app(root.clone());
    reopened.open_interactive_session_card(session_id);
    let text = render_to_text(&mut reopened, 140, 38);
    assert!(
        text.contains("Context compacted") || text.contains("Compaction"),
        "{text}"
    );
    assert!(text.contains("Ctx 10%"), "{text}");
}

#[test]
fn opencode_agent_picker_cold_warm_typing_and_repaint_are_disk_free() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (tx, log) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    app.pick_agent(None);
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
            .opencode_agent
            .as_deref(),
        Some("bu")
    );
}

#[tokio::test]
async fn opencode_fork_preserves_history_and_filters_external_sessions() {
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
    let listed = crate::acp::sessions::list(&root, BTreeSet::from(["fake-opencode".into()]))
        .await
        .unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed[0].preview);
    assert!(!listed[1].preview);
    use crate::acp::sessions;
    assert!(sessions::preview(&root, "grant").await.is_err());
    assert!(
        sessions::preview(&root, "external")
            .await
            .unwrap()
            .contains("inherited response")
    );
    let (fork, messages) = sessions::fork(&root, "grant", true).await.unwrap();
    assert_eq!(fork.session_id, "forked-opencode");
    assert!(
        matches!(messages.as_slice(),[sessions::Message::Agent(text)] if text=="inherited response")
    );
}
