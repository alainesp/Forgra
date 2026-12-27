use super::*;
use crate::tui::ask_chat::{ask_execution, ask_turn_paths};

#[test]
fn copy_reply_ask_original_worker() {
    let (_temp, root) = temp_root();
    let text = "  **Answer**\n";
    let (id, dir) = write_completed_ask_task(&root, "ask", "Original", text);
    fs::write(dir.join("01-ask/output.md"), text).unwrap();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    app.continue_ask(id);
    loop {
        let message = rx.blocking_recv().unwrap();
        let ready = matches!(message, TuiMessage::ChatHistory(..));
        app.handle_tui_message(message);
        if ready {
            break;
        }
    }
    assert_eq!(&*app.current_reply().unwrap().1.text, text);
}

#[test]
fn indexed_transcript_ask_partial_replies_reach_earlier_sections_and_failed_tail() {
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root).unwrap().unwrap();
    let index = record.push_running_turn(None, None);
    let log = ask_turn_paths(&key.dir(&root), index)
        .markdown
        .with_extension("partial");
    let event = |s: &str| encode_transcript_event(&TranscriptEvent::agent(s)).unwrap();
    fs::write(
        &log,
        format!(
            "{}{}{}",
            event("first"),
            encoded_transcript(&TranscriptEvent::tool_output(
                Some("warning".into()),
                None,
                "middle",
            ))
            .repeat(256),
            event("last")
        ),
    )
    .unwrap();
    let mut folds = TranscriptFoldState::default();
    let boundary = event("first").len() as u64;
    for copying in [false, true] {
        let (_, source) = crate::tui::ask_chat::bounded_ask_history(
            &root,
            &record,
            &folds,
            copying,
            Some((index, boundary)),
        )
        .unwrap();
        let text = source
            .events
            .iter()
            .map(TranscriptEvent::body)
            .collect::<String>();
        assert!(text.contains("first") && !text.contains("middle"));
    }
    for failed in [false, true] {
        if failed {
            record.mark_terminal(InteractiveSessionStatus::Failed);
        }
        for (section, expected) in [(None, "last"), (Some(1), "first"), (Some(0), "Answer")] {
            folds.section = section;
            let (_, source) =
                crate::tui::ask_chat::indexed_ask_history(&root, &record, &folds, false).unwrap();
            let text = source
                .events
                .iter()
                .map(TranscriptEvent::body)
                .collect::<String>();
            assert!(text.contains(expected), "{text}");
            assert_eq!(text.contains("Reply failed"), failed && section.is_none());
        }
    }
}

#[test]
fn indexed_transcript_ask_streamed_answer_stays_together() {
    let (_temp, root) = temp_root();
    let (id, dir) = write_completed_ask_task(&root, "ask", "Original", "Unique answer");
    let row = |s: &str| encode_transcript_event(&TranscriptEvent::agent(s)).unwrap();
    fs::write(
        dir.join("01-ask/transcript.md"),
        format!(
            "{}{}{}",
            row("x").repeat(255),
            row("Unique "),
            row("answer")
        ),
    )
    .unwrap();
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let record = app.focused_ask().unwrap().load(&root).unwrap().unwrap();
    let (_, source) =
        crate::tui::ask_chat::indexed_ask_history(&root, &record, &Default::default(), false)
            .unwrap();
    assert!(source.page_counts.is_empty());
    assert_eq!(source.events.last().unwrap().body().trim(), "Unique answer");
    assert_eq!(source.events[1].body(), "x".repeat(255));
}

#[test]
fn indexed_transcript_ask_oversized_original_deduplicates_across_parts() {
    let (_temp, root) = temp_root();
    let answer = "opening ".to_owned() + &"abc ".repeat(33_000) + "ending";
    let (id, dir) = write_completed_ask_task(&root, "ask", "Original", &answer);
    let mut log = String::new();
    for chunk in answer.as_bytes().chunks(211) {
        log.push_str(&encoded_transcript(&TranscriptEvent::agent(
            std::str::from_utf8(chunk).unwrap(),
        )));
    }
    fs::write(dir.join("01-ask/transcript.md"), log).unwrap();
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let record = app.focused_ask().unwrap().load(&root).unwrap().unwrap();
    let mut folds = TranscriptFoldState::default();
    let mut joined = String::new();
    let (_, tail) =
        crate::tui::ask_chat::indexed_ask_history(&root, &record, &folds, false).unwrap();
    let reads = || {
        tail.indexes[0]
            .body_reads
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    let limit = answer.len() - 128 * 1024 + 1024;
    assert!(reads() <= limit, "{} bytes read", reads());
    let before = reads();
    let _ = crate::tui::ask_chat::indexed_ask_history(&root, &record, &folds, false).unwrap();
    assert_eq!(reads(), before);
    for section in 0..3 {
        folds.section = Some(section);
        let (_, source) =
            crate::tui::ask_chat::indexed_ask_history(&root, &record, &folds, false).unwrap();
        assert_eq!(source.page_counts[&usize::MAX], 3);
        assert!(source.answer_part.is_some());
        assert_eq!(
            native_prompt_text(&source.events[0]).is_some(),
            section == 0
        );
        for event in source.events {
            if native_prompt_text(&event).is_none() {
                joined.push_str(event.body());
            }
        }
    }
    assert_eq!(joined, answer);
    let (_, copied) =
        crate::tui::ask_chat::indexed_ask_history(&root, &record, &folds, true).unwrap();
    assert!(copied.answer_part.is_none());
    assert_eq!(copied.events.last().unwrap().body().trim(), answer);
}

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
fn indexed_transcript_continue_keeps_three_streamed_tables_and_follows_tail() {
    let (_temp, root) = temp_root();
    let fixtures = [
        ("OriginalWord", 350, 11_659),
        ("FirstWord", 455, 1_972),
        ("SecondWord", 757, 3_010),
    ];
    let answer = |word: &str, size: usize| {
        let header = format!("{word}\n\n|Column|Value|\n|---|---|\n|a|42|\n\n");
        let tail = format!("\n\nEnd-{size}");
        let n = size - header.len() - tail.len();
        header + &"padding ".repeat(n.div_ceil(8))[..n] + &tail
    };
    let stream = |word: &str, count: usize, size: usize| {
        let text = answer(word, size);
        let command = |method: &str| {
            encoded_transcript(
                &TranscriptEvent::tool_output(
                    Some(method.into()),
                    Some("command".into()),
                    "hidden",
                )
                .with_item_id(Some(word.into())),
            )
        };
        let mut log = command("item/started");
        for i in 0..count {
            let chunk = &text[i * size / count..(i + 1) * size / count];
            log.push_str(&encoded_transcript(&TranscriptEvent::agent(chunk)));
            if i % 7 == 0 {
                log.push_str(&command("item/commandExecution/outputDelta"));
            }
        }
        log
    };
    let (word, count, size) = fixtures[0];
    let (id, dir) = write_completed_ask_task(&root, "ask", "Original", &answer(word, size));
    fs::write(dir.join("01-ask/transcript.md"), stream(word, count, size)).unwrap();
    let mut setup = test_app(root.clone());
    setup.continue_ask(id);
    let key = setup.focused_ask().unwrap();
    let mut record = key.load(&root).unwrap().unwrap();
    for &(word, count, size) in &fixtures[1..] {
        let index = record.push_running_turn(None, None);
        record
            .ask
            .as_mut()
            .unwrap()
            .launches
            .insert(index, codex_launch_options("Next"));
        fs::write(
            ask_turn_paths(&key.dir(&root), index).markdown,
            stream(word, count, size),
        )
        .unwrap();
        record.mark_terminal(InteractiveSessionStatus::Completed);
    }
    save_interactive_session(&root, &record).unwrap();
    drop(setup);
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    app.continue_ask(id);
    let tab = app.active_tab_id().unwrap();
    let message = loop {
        let message = rx.blocking_recv().unwrap();
        if matches!(message, TuiMessage::ChatHistory(..)) {
            break message;
        }
        app.handle_tui_message(message);
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    for width in [120, 120, 110] {
        assert!(render_to_text(&mut app, width, 24).contains("Loading transcript"));
    }
    app.handle_tui_message(message);
    let tail = render_to_text(&mut app, 120, 24);
    assert!(app.layout.composer_toggle.is_none());
    assert!(tail.contains("End-3010"), "{tail}");
    let chat = codex_session_tab_ref(&app, tab);
    assert!(chat.follow_tail && chat.scroll > 0);
    let history = &chat.history.as_ref().unwrap().1;
    assert!(history.page_counts.is_empty());
    let joined = history
        .events
        .iter()
        .map(TranscriptEvent::body)
        .collect::<String>();
    for (word, _, size) in fixtures {
        assert_eq!(joined.matches(&answer(word, size)).count(), 1);
    }
    app.scroll_codex_session_by_id(tab, -100_000);
    let all = render_to_text(&mut app, 120, 400);
    for (word, _, _) in fixtures {
        assert_eq!(all.matches(word).count(), 1, "{word}");
    }
    assert_eq!(all.matches("Column │ Value").count(), 3);
    assert_eq!(all.matches("a      │ 42").count(), 3);
    assert!(!all.contains("Answer part"));
    assert!(codex_session_tab_ref(&app, tab).history_request.is_none());
}

#[test]
fn indexed_transcript_ask_combines_only_within_all_three_limits() {
    let (_temp, root) = temp_root();
    let (id, dir) = write_completed_ask_task(&root, "ask", "Original", "A");
    fs::write(
        dir.join("01-ask/transcript.md"),
        encoded_transcript(&TranscriptEvent::agent("A")),
    )
    .unwrap();
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root).unwrap().unwrap();
    let index = record.push_running_turn(None, None);
    record.mark_terminal(InteractiveSessionStatus::Completed);
    let path = ask_turn_paths(&key.dir(&root), index).markdown;
    let load = |record: &InteractiveSessionRecord, folds: &TranscriptFoldState| {
        crate::tui::ask_chat::indexed_ask_history(&root, record, folds, false)
            .unwrap()
            .1
    };
    let notice = encoded_transcript(&TranscriptEvent::tool_output(
        Some("warning".into()),
        None,
        "x",
    ));
    for (log, combined) in [
        (notice.repeat(255), true),
        (notice.repeat(256), false),
        (
            encoded_transcript(&TranscriptEvent::agent("x".repeat(131071))),
            true,
        ),
        (
            encoded_transcript(&TranscriptEvent::agent("x".repeat(131072))),
            false,
        ),
    ] {
        fs::write(&path, log).unwrap();
        let mut folds = TranscriptFoldState::default();
        let last = load(&record, &folds);
        assert_eq!(last.page_counts.is_empty(), combined);
        if !combined {
            assert_eq!(last.page_counts[&usize::MAX], 2);
            assert!(folds.change_page(&[], &[], &last.page_counts, 1, 0..1, -1));
            let first = load(&record, &folds);
            assert_eq!(first.events.last().unwrap().body().trim(), "A");
            assert!(folds.change_page(&[], &[], &first.page_counts, 1, 0..1, 1));
            assert_eq!(load(&record, &folds).events, last.events);
        }
    }
    fs::write(path, &notice).unwrap();
    for logs in 3..=17 {
        let index = record.push_running_turn(None, None);
        record.mark_terminal(InteractiveSessionStatus::Completed);
        fs::write(ask_turn_paths(&key.dir(&root), index).markdown, &notice).unwrap();
        if logs >= 16 {
            let source = load(&record, &Default::default());
            assert_eq!(source.page_counts.is_empty(), logs == 16);
        }
    }
}

#[test]
fn ask_replay_shows_original_images_without_fallback_instructions() {
    let custom = crate::prompt_catalog::IMAGE_ONLY_FALLBACK.replace("Inspect", "Describe");
    for (prompt, expected) in [
        (custom.as_str(), "[1 image(s)]"),
        (crate::prompt_catalog::IMAGE_ONLY_FALLBACK, "[1 image(s)]"),
        ("Question", "Question [1 image(s)]"),
    ] {
        let (_temp, root) = temp_root();
        let (id, _) = write_completed_ask_task(&root, "ask", prompt, "Answer");
        let store = ArtifactStore::open(&root, id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        if prompt == custom {
            let mut catalog = PromptCatalog::load_from_owner(&root).unwrap();
            catalog
                .save_override("tui.image_only_fallback", custom.clone(), vec![])
                .unwrap();
            metadata.prompt_snapshot = Some(Box::new(catalog.snapshot_for_workflow("ask")));
            catalog
                .save_override(
                    "tui.image_only_fallback",
                    custom.replace("Describe", "Check"),
                    vec![],
                )
                .unwrap();
        }
        metadata
            .input
            .as_mut()
            .unwrap()
            .image_attachments
            .push(HarnessImageAttachment {
                name: "image.png".into(),
                path: root.join("image.png"),
                mime_type: "image/png".into(),
                width: 1,
                height: 1,
                size_bytes: 1,
            });
        store.replace_metadata(&metadata).unwrap();
        let mut app = test_app(root);
        app.continue_ask(id);
        let tab = app.focused_chat().unwrap();
        assert_eq!(
            native_prompt_text(&tab.semantic_transcript[0]),
            Some(expected)
        );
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
fn image_history_ask_replay_keeps_answer_split_by_receipt_once() {
    use crate::tui::image_history::METHOD;
    let (_temp, root) = temp_root();
    let (id, dir) = write_completed_ask_task(&root, "ask", "Question", "Before after");
    let path = dir.join("01-ask/transcript.md");
    let image = TranscriptEvent::tool_output(Some(METHOD.into()), None, "")
        .with_item_id(Some(uuid::Uuid::new_v4().to_string()));
    let answer = [
        TranscriptEvent::agent("Before "),
        image,
        TranscriptEvent::agent("after"),
    ];
    let log = answer.iter().map(encoded_transcript).collect::<String>();
    fs::write(&path, log).unwrap();
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let record = app.focused_ask().unwrap().load(&root).unwrap().unwrap();
    let (_, source) =
        crate::tui::ask_chat::indexed_ask_history(&root, &record, &Default::default(), false)
            .unwrap();
    assert_eq!(source.events[1..], answer);
    let index = &source.indexes[0];
    assert!(index.streamed_answer(&path, "Before after").unwrap());
    assert!(!index.streamed_answer(&path, "Changed after").unwrap());
}

#[test]
fn ask_replay_keeps_answer_split_by_folded_command_updates_once() {
    let (_temp, root) = temp_root();
    let (id, dir) = write_completed_ask_task(&root, "ask", "Question", "Unique answer");
    let command = |method: &str, body: &str| {
        TranscriptEvent::tool_output(Some(method.into()), Some("command".into()), body)
            .with_item_id(Some("run".into()))
    };
    let events = [
        command("item/started", ""),
        TranscriptEvent::agent("Commentary\n\nUni"),
        command("item/commandExecution/outputDelta", "tool output"),
        TranscriptEvent::agent("que ans"),
        command("item/completed", "").with_status(Some("exit 0".into())),
        TranscriptEvent::agent("wer"),
    ];
    fs::write(
        dir.join("01-ask/transcript.md"),
        events
            .iter()
            .map(|event| encode_transcript_event(event).unwrap())
            .collect::<String>(),
    )
    .unwrap();

    let mut background = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    background.runtime_tx = Some(tx);
    background.continue_ask(id);
    let pending = render_to_text(&mut background, 120, 30);
    assert!(pending.contains("Loading transcript"), "{pending}");
    loop {
        let msg = rx.blocking_recv().unwrap();
        let ready = matches!(msg, TuiMessage::ChatHistory(..));
        background.handle_tui_message(msg);
        if ready {
            break;
        }
    }
    let text = render_to_text(&mut background, 120, 30);
    assert_eq!(text.matches("Unique answer").count(), 1, "{text}");
    assert!(!text.contains("tool output"));

    for _ in 0..2 {
        let mut app = test_app(root.clone());
        app.continue_ask(id);
        let tab = codex_session_tab_ref(&app, app.active_tab_id().unwrap());
        let events = &tab.semantic_transcript;
        assert!(events.iter().any(|e| e.body() == "tool output"));
        let text = render_to_text(&mut app, 120, 30);
        for part in ["Commentary", "Unique answer"] {
            assert_eq!(text.matches(part).count(), 1, "{text}");
        }
    }
}

#[test]
fn ask_replay_keeps_compaction_inline_without_repeating_the_answer() {
    let (_temp, root) = temp_root();
    let (id, dir) = write_completed_ask_task(&root, "ask", "Question", "First line\nLast line");
    let events = [
        TranscriptEvent::agent("Commentary\n\nFirst line\n"),
        TranscriptEvent::context_compaction().with_item_id(Some("notice".into())),
        TranscriptEvent::agent("Last line\n"),
    ];
    fs::write(
        dir.join("01-ask/transcript.md"),
        events
            .iter()
            .map(|event| encode_transcript_event(event).unwrap())
            .collect::<String>(),
    )
    .unwrap();

    for _ in 0..2 {
        let mut app = test_app(root.clone());
        app.continue_ask(id);
        assert!(app.focused_ask().is_some());
        let tab_id = app.active_pane_tab_id().unwrap();
        let tab = app.codex_session_tab_mut_by_id(tab_id).unwrap();
        tab.progress.context = Some(crate::agent_progress::Context {
            used: 42000,
            capacity: None,
        });
        app.icon_mode = IconMode::Unicode;
        let _guard = crate::tui::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 100, 30);
        let area = app.layout.composer.unwrap();
        let header = buffer_row_text(&buffer, area.y, area.x, area.width);
        assert!(
            header.contains("Read-Only") && header.ends_with("Ctx 42k"),
            "{header}"
        );
        assert!(app.layout.progress_hits.is_empty());
        assert!(
            !app.palette_entries("agent progress")
                .iter()
                .any(|entry| entry.label == "Agent Progress")
        );
        let (context_x, context_y) = text_position_in_row(&buffer, "Ctx 42k", area.y)
            .unwrap_or_else(|| panic!("missing context in {header}"));
        app.focus_pane = FocusPane::Main;
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            context_x,
            context_y,
        ));
        assert_eq!(app.focus_pane, FocusPane::Composer);
        assert!(app.progress_dialog.is_none());
        let text = render_to_text(&mut app, 100, 30);
        for part in [
            "Commentary",
            "First line",
            "─ Context compacted ─",
            "Last line",
        ] {
            assert_eq!(text.matches(part).count(), 1, "{text}");
        }
        assert!(text.find("First line") < text.find("Context compacted"));
        assert!(text.find("Context compacted") < text.find("Last line"));
    }
}

#[test]
fn claude_ask_fresh_requires_new_input_and_keeps_the_read_only_answer() {
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Saved answer");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.steps[0].harness = Some(HarnessKind::Claude);
    store.replace_metadata(&metadata).unwrap();
    let before = fs::read(store.metadata_path()).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.continue_ask(id);
    let key = app.focused_ask().unwrap();
    let session = app.focused_chat().unwrap().session_id;
    app.update_interactive_session(session, |record| {
        record.ask.as_mut().unwrap().thread_id = Some(uuid::Uuid::new_v4().to_string());
    })
    .unwrap()
    .persistence
    .unwrap();
    assert!(key.acp_resume(&root, &root).is_err());
    app.captured_chat_launches = Some(Vec::new());
    for _ in 0..2 {
        let _guard = crate::tui::guarded_fs::forbid_io();
        app.composer.set_prompt("/fr".into());
        app.refresh_slash_completion(false);
        assert_eq!(app.composer_slash_command_matches()[0].name, "/fresh");
        render_to_text(&mut app, 120, 32);
    }
    app.composer.set_prompt("/fresh".into());
    app.submit_slash_command(&tx, &logs).unwrap();
    assert!(app.error_message.take().unwrap().contains("<question>"));
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    app.composer.set_prompt("/fresh Explain more".into());
    app.submit_slash_command(&tx, &logs).unwrap();
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(app.focused_ask(), Some(key));
    assert_eq!(app.focused_chat().unwrap().session_id, session);
    let launches = app.captured_chat_launches.unwrap();
    assert_eq!(launches.len(), 1);
    let mut launch = launches[0].clone();
    assert!(launch.turn_approval(true).1);
    key.saved_context(&root, &mut launch).unwrap();
    assert!(launch.prompt.contains("Saved answer"));
    assert_eq!(launch.prompt.matches("Explain more").count(), 1);
    assert_eq!(fs::read(store.metadata_path()).unwrap(), before);
}

#[test]
fn ask_plan_queue_keeps_raw_skill_images_and_frozen_mode() {
    for harness in InteractiveHarness::all() {
        let (_tmp, root) = temp_root();
        let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
        let store = ArtifactStore::open(&root, id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.steps[0].harness = Some(harness.harness_kind());
        store.replace_metadata(&metadata).unwrap();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.continue_ask(id);
        assert_eq!(app.focused_chat().unwrap().harness, harness);
        let key = app.focused_ask().unwrap();
        let tab = app.active_pane_tab_id().unwrap();
        let session = app.focused_chat().unwrap().session_id;
        app.update_interactive_session(session, |record| {
            record.push_running_turn(None, None);
        })
        .unwrap()
        .persistence
        .unwrap();
        app.codex_session_tab_mut_by_id(tab).unwrap().status = CodexSessionStatus::Running;
        app.cached_skill_names = vec!["inspect".into()];
        app.add_composer_png_attachment(composer_png_attachment("mode.png", 2, 1, 8))
            .unwrap();
        for command in ["/plan", "/plan /inspect routing", "/default next"] {
            app.composer.set_prompt(command.into());
            app.handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            assert!(
                app.error_message.is_none(),
                "{harness:?} {:?}",
                app.error_message
            );
            if command == "/plan" {
                assert_eq!(app.composer.image_attachments.len(), 1);
                assert!(app.focused_chat().unwrap().queued_turns.is_empty());
            }
        }
        let queue = &app.focused_chat().unwrap().queued_turns;
        assert_eq!(queue.len(), 2);
        assert_eq!(queue[0].preset, InteractivePreset::Plan);
        let claude = harness == InteractiveHarness::Claude;
        assert_eq!(queue[0].skill.as_deref(), (!claude).then_some("inspect"));
        assert_eq!(queue[0].image_attachments.len(), 1);
        assert_eq!(queue[0].prompt.matches("routing").count(), 1);
        assert_eq!(queue[1].preset, InteractivePreset::Default);
        assert_eq!(queue[1].prompt, "next");
        let saved = key.load(&root).unwrap().unwrap();
        assert_eq!(
            saved.ask.unwrap().launches[&2].prompt,
            if claude {
                "/inspect routing"
            } else {
                "routing"
            }
        );
        assert_eq!(
            saved.composer_settings.unwrap().0,
            InteractivePreset::Default
        );
    }
}

#[tokio::test]
async fn ask_plan_handoffs_preserve_origin_and_open_only_one_destination() {
    // The app-server shim cannot host the embedded Claude worker. See tests/support/claude.rs.
    for harness in InteractiveHarness::all().filter(|h| *h != InteractiveHarness::Claude) {
        let _open = (harness == InteractiveHarness::OpenCode)
            .then(crate::harness_adapters::opencode_acp_shim);
        let _shim = (harness != InteractiveHarness::OpenCode)
            .then(|| crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat"));
        for choice in [4, 0, 1] {
            let (_tmp, root) = temp_git_root();
            fs::write(root.join("proposal-test"), "").unwrap();
            let (id, _) =
                write_completed_ask_task(&root, "ask", "Original prompt", "Original reply");
            let store = ArtifactStore::open(&root, id).unwrap();
            let mut metadata = store.read_metadata().unwrap();
            metadata.steps[0].harness = Some(harness.harness_kind());
            store.replace_metadata(&metadata).unwrap();
            if harness == InteractiveHarness::Copilot {
                crate::copilot_trust::update(&root, false, false, false).unwrap();
            }
            let mut app = test_app(root.clone());
            app.max_active_tasks = 0;
            app.continue_ask(id);
            if harness == InteractiveHarness::Copilot {
                app.composer.active_target_config_mut().model = Some("fixture".to_owned());
            }
            let chat = app.active_pane_tab_id().unwrap();
            let key = app.focused_ask().unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let (logs, _) = mpsc::unbounded_channel();
            let press = |app: &mut TuiApp, code| {
                app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                    .unwrap()
            };
            let input = if harness == InteractiveHarness::OpenCode {
                "/plan propose a plan"
            } else {
                "/plan probe-plan"
            };
            app.cached_skill_names = vec!["inspect".into()];
            {
                let _guard = super::super::guarded_fs::forbid_io();
                for _ in 0..2 {
                    app.handle_composer_paste_text("/plan /ins");
                    assert_eq!(app.composer_slash_command_matches()[0].name, "/inspect");
                    render_to_buffer(&mut app, 110, 32);
                    app.composer.clear_prompt();
                }
            }
            app.composer.set_prompt(input.into());
            app.composer.slash_completion = None;
            press(&mut app, KeyCode::Enter);
            while app.focused_chat().unwrap().status.is_running() {
                app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
            }
            assert!(app.plan_ready(), "{harness:?} {:?}", app.error_message);
            let record = key.load(&root).unwrap().unwrap();
            assert_eq!(record.composer_settings.unwrap().0, InteractivePreset::Plan);
            let launch = &record.ask.unwrap().launches[&1];
            assert_eq!(launch.prompt, input.strip_prefix("/plan ").unwrap());
            assert_eq!(
                launch.harness_options.codex_sandbox,
                Some(CodexSandboxMode::ReadOnly)
            );
            {
                let _guard = super::super::guarded_fs::forbid_io();
                for _ in 0..2 {
                    let text = render_to_text(&mut app, 110, 32);
                    assert!(text.contains("Implement with Ask context"), "{text}");
                }
            }
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            let approved = take_test_clipboard_text().unwrap();
            assert!(!approved.is_empty() && app.plan_visible());
            if choice == 0 {
                app.update_interactive_session(record.id, |record| {
                    record
                        .ask
                        .as_mut()
                        .unwrap()
                        .launches
                        .get_mut(&1)
                        .unwrap()
                        .image_attachments
                        .push(HarnessImageAttachment {
                            name: "missing".into(),
                            path: root.join("missing.png"),
                            mime_type: "image/png".into(),
                            width: 1,
                            height: 1,
                            size_bytes: 1,
                        });
                })
                .unwrap()
                .persistence
                .unwrap();
            }
            if choice != 4 {
                if harness == InteractiveHarness::OpenCode {
                    crate::opencode_trust::trust_opencode_repository_only(&root).unwrap();
                }
                app.captured_chat_launches = Some(Vec::new());
                press(&mut app, KeyCode::Down);
                if choice == 1 {
                    press(&mut app, KeyCode::Down);
                }
            }
            press(&mut app, KeyCode::Enter);
            assert!(
                app.error_message.is_none(),
                "{harness:?} {:?}",
                app.error_message
            );
            if choice == 0 {
                assert!(
                    render_to_text(&mut app, 110, 32)
                        .contains("Continue without affected attachments")
                );
                press(&mut app, KeyCode::Enter);
                assert_eq!(app.active_pane_tab_id(), Some(chat));
                press(&mut app, KeyCode::Down);
                press(&mut app, KeyCode::Enter);
                press(&mut app, KeyCode::Up);
                press(&mut app, KeyCode::Enter);
            }
            if choice != 4 && harness == InteractiveHarness::Muse {
                assert_eq!(app.focused_ask(), Some(key));
                assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
                assert!(render_to_text(&mut app, 140, 36).contains("Writable chat"));
                press(&mut app, KeyCode::Char('1'));
                assert!(app.error_message.is_none(), "{:?}", app.error_message);
            }
            let destination = app.active_pane_tab_id().unwrap();
            assert_ne!(chat, destination, "{harness:?}");
            if choice != 4 {
                let launch = &app.captured_chat_launches.as_ref().unwrap()[0];
                assert_eq!(launch.preset, InteractivePreset::Default);
                assert_eq!(launch.prompt.matches(&approved).count(), 1);
                assert_eq!(launch.prompt.contains("Original reply"), choice == 0);
                assert_eq!(launch.prompt.contains("Original prompt"), choice == 0);
                assert!(
                    !launch
                        .display_prompt
                        .as_ref()
                        .unwrap()
                        .contains("Original reply")
                );
                assert!(app.focused_ask().is_none());
            } else {
                assert_eq!(app.active_tasks.len(), 1);
                let task = app.active_tasks.values().next().unwrap().task_id.unwrap();
                let imported = ArtifactStore::open(&root, task).unwrap();
                let execution = imported.execution(1).unwrap();
                let prompt = fs::read_to_string(execution.root().join("prompt.md")).unwrap();
                assert!(prompt.contains("Original prompt") && prompt.contains("Original reply"));
                assert_eq!(
                    fs::read_to_string(execution.root().join("plan.md")).unwrap(),
                    approved
                );
                let source: serde_json::Value =
                    read_json(execution.root().join("interactive-source.json")).unwrap();
                assert_eq!(source["ask"], json!(key));
            }
            app.activate_tab_by_id(chat);
            assert_eq!(app.focused_ask(), Some(key));
            let text = render_to_text(&mut app, 110, 32);
            if choice == 4 {
                assert!(text.contains("Open task"), "{text}");
                press(&mut app, KeyCode::Enter);
                assert_eq!(app.active_tasks.len(), 1);
            } else {
                assert!(text.contains("Open implementation chat"), "{text}");
                press(&mut app, KeyCode::Enter);
                assert_eq!(app.active_pane_tab_id(), Some(destination));
                assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
                if choice == 0 && harness == InteractiveHarness::OpenCode {
                    let first = app.focused_chat().unwrap().session_id;
                    app.handle_codex_session_event(
                        destination,
                        CodexSessionEvent::Failed {
                            error: "startup failed".into(),
                        },
                    );
                    assert!(app.focused_chat().unwrap().is_draft);
                    app.codex_session_tab_mut_by_id(destination)
                        .unwrap()
                        .harness = InteractiveHarness::Codex;
                    app.composer.interactive_harness = InteractiveHarness::Codex;
                    app.focus_pane = FocusPane::Composer;
                    press(&mut app, KeyCode::Enter);
                    assert_eq!(app.captured_chat_launches.take().unwrap().len(), 1);
                    assert!(app.error_message.take().unwrap().contains("Ask provider"));
                    app.codex_session_tab_mut_by_id(destination)
                        .unwrap()
                        .harness = harness;
                    app.composer.interactive_harness = harness;
                    press(&mut app, KeyCode::Enter);
                    let retry = app.focused_chat().unwrap().session_id;
                    assert_ne!(first, retry);
                    while app.focused_chat().unwrap().status.is_running() {
                        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
                    }
                    assert!(app.error_message.is_none(), "{:?}", app.error_message);
                    app.close_tab_by_id(destination);
                    assert!(app.tab_by_id(destination).is_none());
                    app.activate_tab_by_id(chat);
                    press(&mut app, KeyCode::Enter);
                    assert_eq!(app.focused_chat().unwrap().session_id, retry);
                }
            }
            assert_eq!(
                store.read_markdown_artifact("ask").unwrap().trim(),
                "Original reply"
            );
        }
    }
}

#[test]
fn continue_dialog_and_output_preserve_draft_and_reopen_one_chat() {
    let (_temp, root) = temp_root();
    let (mut app, tx, log) = test_app_with_channels(root.clone());
    let (id, dir) = write_completed_ask_task(&root, "ask", "Question", "Unique answer");
    let store = ArtifactStore::open(&root, id).unwrap();
    let source = fs::read(store.metadata_path()).unwrap();
    let events = [
        TranscriptEvent::tool_call("command", None, json!({}), "Command")
            .with_command(Some("cargo test".into())),
        TranscriptEvent::agent("Unique answer"),
    ];
    fs::write(
        dir.join("01-ask/transcript.md"),
        events
            .iter()
            .map(|e| encode_transcript_event(e).unwrap())
            .collect::<String>(),
    )
    .unwrap();
    app.refresh_tasks();
    app.composer.set_prompt("unsent draft".into());
    app.composer
        .image_attachments
        .push(ComposerImageAttachment {
            name: "one".into(),
            width: 1,
            height: 1,
            size_bytes: 1,
            png_bytes: vec![1],
        });
    app.enqueue_completion_result_dialog_for_task(id);
    show_dashboard_for_modal(&mut app);
    app.reveal_pending_modal_dialogs();
    render_to_buffer(&mut app, 36, 16);
    assert_eq!(app.layout.completion_result_button_hits.len(), 3);
    assert_eq!(
        app.focused_completion_result_dialog_button(),
        CompletionResultDialogButton::OpenRun
    );
    for code in [
        KeyCode::Right,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Enter,
    ] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap();
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert!(app.composer.prompt.is_empty());
    assert!(app.composer.image_attachments.is_empty());
    let tab_id = app.active_tab_id().unwrap();
    let session = codex_session_tab_ref(&app, tab_id);
    assert_eq!(session.semantic_transcript.len(), 3);
    assert!(session.follow_tail);
    assert!(session.active_turn_index.is_none());
    assert_eq!(session.cwd, root);
    let session_id = session.session_id;
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Read-Only"), "{text}");
    app.composer.set_prompt("/plan".into());
    assert_eq!(app.composer_slash_command_matches()[0].name, "/plan");
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert!(app.composer.prompt.is_empty());
    let header = render_to_text(&mut app, 100, 30);
    assert!(
        header.contains("Read-Only")
            && header
                .find("Plan")
                .is_some_and(|plan| plan < header.find("Read-Only").unwrap()),
        "{header}"
    );
    for command in ["/review", "/clear", "/approval", "/provider"] {
        app.composer.set_prompt(command.into());
        assert!(app.composer_slash_command_matches().is_empty());
        app.submit_slash_command(&tx, &log).unwrap();
        assert!(app.error_message.take().unwrap().contains("read-only"));
    }
    app.composer.clear_prompt();
    assert_eq!(text.matches("Unique answer").count(), 1, "{text}");
    assert!(text.contains("Question"), "{text}");
    assert!(
        text.contains("1 command") && !text.contains("cargo test"),
        "{text}"
    );
    assert!(app.toggle_first_visible_codex_session_fold(tab_id));
    assert!(render_to_text(&mut app, 100, 30).contains("cargo test"));
    assert!(app.ask_for_task(id).unwrap().turns.is_empty());
    assert_eq!(app.dashboard_cards().len(), 1);
    assert!(load_interactive_sessions(&root).unwrap().is_empty());
    app.open_core_tab(MainView::Dashboard);
    app.open_dashboard_step_output(TaskCardSelection::Recent(id), 0);
    let preview = render_to_text(&mut app, 100, 24);
    assert!(preview.contains("[ View Artifacts ]"), "{preview}");
    assert_eq!(app.layout.completion_result_button_hits.len(), 2);
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert!(matches!(active_tab_kind(&app), Some(MainTabKind::Task(_))));
    assert_eq!(app.composer.prompt, "unsent draft");
    assert_eq!(app.composer.image_attachments.len(), 1);
    let output = app.active_tab_id().unwrap();
    let state = app.task_output_state_for_tab(output).unwrap();
    let index = state.entries.iter().position(|entry| matches!(entry, crate::tui::TaskOutputEntry::File { label, .. } if label == "transcript.md")).unwrap();
    app.activate_task_output_index(output, index);
    let usage = app
        .dashboard_task_projections
        .get_mut(&id)
        .unwrap()
        .transcripts
        .entry("01-ask/transcript.md".into())
        .or_default();
    usage.tokens.tokens_read = 10200;
    usage.tokens.tokens_written = 2300;
    usage.tokens.tokens_cached = 8000;
    for mode in [IconMode::Ascii, IconMode::Unicode] {
        app.icon_mode = mode;
        for width in [320, 150, 320] {
            let text = render_to_text(&mut app, width, 24);
            let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
            let action = task_output_action_hit(&app, TaskOutputAction::Continue);
            assert!(action.area.right() < copy.area.x);
            if width == 150 {
                assert!(text.contains("12.5k tokens"), "{text}");
            } else {
                assert!(text.contains("10.2k in · 2.3k out · 8.0k cached"), "{text}");
            }
        }
    }
    let hit = task_output_action_hit(&app, TaskOutputAction::Continue);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(app.active_tab_id(), Some(tab_id));
    app.close_active_tab();
    app.open_core_tab(MainView::Dashboard);
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    app.open_selected_dashboard_task();
    assert_eq!(
        codex_session_tab_ref(&app, app.active_tab_id().unwrap()).session_id,
        session_id
    );
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    let reopened = render_to_text(&mut app, 100, 30);
    assert!(
        reopened.contains("1 command") && !reopened.contains("cargo test"),
        "{reopened}"
    );
    assert_eq!(fs::read(store.metadata_path()).unwrap(), source);
    assert_eq!(
        store.read_markdown_artifact("ask").unwrap(),
        "Unique answer"
    );
    app.close_active_tab();
    app.open_core_tab(MainView::Dashboard);
    app.enqueue_completion_result_dialog_for_task(id);
    app.reveal_pending_modal_dialogs();
    render_to_buffer(&mut app, 100, 24);
    let hit = completion_result_button_hit(&app, CompletionResultDialogButton::Continue);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(
        codex_session_tab_ref(&app, app.active_tab_id().unwrap()).session_id,
        session_id
    );
    let mut passive = test_app(root.clone());
    passive.continue_ask(id);
    assert!(passive.focused_ask().is_some());
    passive.submit_focused_codex_session_turn(codex_launch_options("no"), &tx);
    assert_passive_error(&passive);
    assert!(passive.ask_for_task(id).unwrap().turns.is_empty());
}

#[test]
fn saved_context_excludes_tools_failed_turns_and_oversized_history() {
    let (_temp, root) = temp_root();
    let (id, dir) = write_completed_ask_task(&root, "ask", "Original", "Authoritative answer");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata
        .input
        .as_mut()
        .unwrap()
        .image_attachments
        .push(HarnessImageAttachment {
            name: "missing".into(),
            path: "attachments/missing.png".into(),
            mime_type: "image/png".into(),
            width: 1,
            height: 1,
            size_bytes: 1,
        });
    fs::create_dir_all(store.attachments_dir()).unwrap();
    let path = store.attachments_dir().join("available.png");
    fs::write(&path, [1]).unwrap();
    let images = &mut metadata.input.as_mut().unwrap().image_attachments;
    images.push(HarnessImageAttachment {
        path: path.clone(),
        name: "available".into(),
        ..images[0].clone()
    });
    store.replace_metadata(&metadata).unwrap();
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root).unwrap().unwrap();
    for (prompt, body) in [
        ("large", "x".repeat(65536)),
        ("earlier", "one".into()),
        ("later", "two".into()),
        ("failed", "partial".into()),
    ] {
        let index = record.push_running_turn(Some("unknown-model".into()), None);
        record
            .ask
            .as_mut()
            .unwrap()
            .launches
            .insert(index, codex_launch_options(prompt));
        let path = ask_turn_paths(&key.dir(&root), index).markdown;
        let tool = TranscriptEvent::tool_output(None, None, "excluded log");
        fs::write(
            path,
            encode_transcript_event(&tool).unwrap()
                + &encode_transcript_event(&TranscriptEvent::agent(body)).unwrap(),
        )
        .unwrap();
        record.mark_terminal(if prompt == "failed" {
            InteractiveSessionStatus::Failed
        } else {
            InteractiveSessionStatus::Completed
        });
    }
    save_interactive_session(&root, &record).unwrap();
    let mut options = codex_launch_options("current");
    let notice = key.saved_context(&root, &mut options).unwrap();
    assert!(notice.contains("omitted") && notice.contains("unavailable"));
    assert_eq!(options.image_attachments.len(), 1);
    assert_eq!(fs::read(&options.image_attachments[0].path).unwrap(), [1]);
    let text = options.prompt;
    for part in [
        "Original",
        "Authoritative answer",
        "earlier",
        "later",
        "current",
    ] {
        assert!(text.contains(part));
    }
    assert!(text.find("earlier") < text.find("later"));
    for part in ["large", "excluded log", "failed", "partial"] {
        assert!(!text.contains(part));
    }
    let index = record.push_running_turn(None, None);
    record.mark_turn_running(Some(index), 5);
    let mut launch = codex_launch_options("final question");
    launch.preset = InteractivePreset::Plan;
    record.ask.as_mut().unwrap().launches.insert(index, launch);
    let events = [
        TranscriptEvent::agent("Approved plan"),
        TranscriptEvent::tool_call(
            "item/tool/requestUserInput",
            None,
            json!({"questions":[{"question":"Private", "isSecret":true}]}),
            "Question",
        ),
        codex_session_answer_marker_event(5, "private-answer").unwrap(),
    ];
    fs::write(
        ask_turn_paths(&key.dir(&root), index).markdown,
        events
            .iter()
            .map(|e| encode_transcript_event(e).unwrap())
            .collect::<String>(),
    )
    .unwrap();
    record.mark_terminal(InteractiveSessionStatus::Completed);
    save_interactive_session(&root, &record).unwrap();
    let context = key
        .implementation_context(&root, record.id, 5, "Approved plan")
        .unwrap();
    assert_eq!((context.exchanges, context.omitted), (3, 1));
    assert!(context.background.contains("earlier") && context.background.contains("later"));
    for excluded in [
        "large",
        "excluded log",
        "partial",
        "private-answer",
        "Approved plan",
    ] {
        assert!(
            !context.background.contains(excluded),
            "{}",
            context.background
        );
    }
    metadata.status = TaskStatus::WaitingForUser;
    assert!(ask_execution(&metadata).is_none());
    mark_audit_codebase_task_metadata(&dir, None, "inventory");
    assert!(ask_execution(&store.read_metadata().unwrap()).is_none());
}

#[test]
fn ask_recovery_and_charts_account_for_turns_without_idle_time() {
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root).unwrap().unwrap();
    let now = OffsetDateTime::now_utc();
    for (model, age) in [("unknown-model", 500), ("gpt-5.3-codex", 5)] {
        let index = record.push_running_turn(Some(model.into()), Some("standard".into()));
        record.mark_turn_running(Some(index), index.into());
        record.mark_terminal(InteractiveSessionStatus::Completed);
        let t = record.turns.last_mut().unwrap();
        t.started_at = Some(now - time::Duration::seconds(age));
        t.completed_at = Some(now - time::Duration::seconds(age - 2));
        t.usage.tokens_read = 10000;
    }
    record.push_running_turn(None, None);
    save_interactive_session(&root, &record).unwrap();
    drop(app);
    let mut app = test_app(root.clone());
    let chat = app.ask_for_task(id).unwrap();
    assert_eq!(chat.status, InteractiveSessionStatus::Killed);
    assert_eq!(chat.turns[2].status, InteractiveSessionTurnStatus::Killed);
    assert_eq!(
        app.recent_task(id).unwrap().metadata.status,
        TaskStatus::Completed
    );
    assert_eq!(app.dashboard_cards().len(), 1);
    app.refresh_chart_cache();
    let chart = app.charts.cached_aggregation().unwrap();
    assert_eq!(chart.tasks.len(), 1);
    assert_eq!(chart.step_cost_time.len(), 1);
    assert_eq!(chart.totals.usage.tokens_read, 20000);
    assert_eq!(chart.totals.unknown_price_usage.tokens_read, 10000);
    assert!(chart.totals.elapsed_ms < 10000);
    app.charts.filters.models.insert("gpt-5.3-codex".into());
    app.refresh_chart_filter_cache();
    app.refresh_chart_cache();
    let chart = app.charts.cached_aggregation().unwrap();
    assert_eq!(chart.totals.elapsed_ms, 2000);
    assert_eq!(chart.totals.usage.tokens_read, 10000);
    assert!(chart.totals.known_cost_usd > 0.0);
    crate::task_runner::cleanup_task(&root, id).unwrap();
    assert!(!key.dir(&root).exists());
}

#[tokio::test]
async fn native_resume_and_expiry_use_one_submission_per_question_for_both_providers() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for provider in [HarnessKind::Codex, HarnessKind::Antigravity] {
        let (_temp, root) = temp_root();
        let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Saved answer");
        let store = ArtifactStore::open(&root, id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.steps[0].harness = Some(provider);
        write_forgra_config(
            &root,
            r#"{"roles":{"ask":"quick"},"harness_profiles":{"quick":{"harness":"codex","codex_service_tier":"ultrafast"}}}"#,
        );
        let mut invocation = dashboard_harness_invocation_audit(
            "ask",
            1,
            HarnessInvocationStatus::Completed,
            "gpt-5.3-codex",
            Default::default(),
        );
        invocation.harness = provider;
        invocation.actual.as_mut().unwrap().thread_id = Some("expired".into());
        metadata.steps[0].latest_harness_invocation =
            Some(StepHarnessInvocationSummary::from(&invocation));
        store.replace_metadata(&metadata).unwrap();
        let mut app = test_app(root.clone());
        app.continue_ask(id);
        let tab = app.active_tab_id().unwrap();
        let key = app.focused_ask().unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        if provider == HarnessKind::Antigravity {
            let path = key.dir(&root).join("acp.json");
            write_json(&path,&json!({"session_id":"expired","cwd":root.join(".forgra/worktrees/pool/reassigned")})).unwrap();
            assert!(!key.acp_resume(&root, &root).unwrap());
            write_json(&path, &json!({"session_id":"expired","cwd":root})).unwrap();
        }
        let _shared = crate::codex_process_pool::CodexProcessPool::global()
            .borrow(&root)
            .await
            .unwrap();
        let mut options = codex_launch_options("first follow-up");
        options.harness_options.approval_policy = Some(ApprovalPolicy::FullAccess);
        options.harness_options.codex_sandbox = Some(CodexSandboxMode::DangerFullAccess);
        if provider == HarnessKind::Codex {
            options.harness_options.model = Some("gpt-5.3-codex".into());
        }
        let fault = set_before_persist_fault_hook(|p| {
            if p.ends_with("session.json") {
                anyhow::bail!("injected failure");
            }
            Ok(())
        });
        app.submit_focused_codex_session_turn(options.clone(), &tx);
        assert!(app.error_message.take().is_some());
        assert!(!codex_session_tab_ref(&app, tab).status.is_running());
        drop(fault);
        app.composer.set_prompt(options.prompt.clone());
        app.submit_focused_codex_session_turn(options.clone(), &tx);
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        assert!(store.try_acquire_execution_lock().unwrap().is_none());
        assert!(crate::task_runner::cleanup_task(&root, id).is_err());
        assert_eq!(app.dashboard_cards()[0].status, "RUNNING");
        assert!(
            codex_session_tab_ref(&app, tab)
                .pending_first_send
                .is_some()
        );
        assert_eq!(
            codex_session_tab_ref(&app, tab)
                .semantic_transcript
                .iter()
                .filter_map(native_prompt_text)
                .next_back(),
            Some("first follow-up")
        );
        app.composer.set_prompt("second follow-up".into());
        let (logs, _) = mpsc::unbounded_channel();
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(codex_session_tab_ref(&app, tab).queued_turns.is_empty());
        app.composer.prompt_history = vec!["previous".into()];
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        assert_eq!(app.composer.prompt, "previous");
        while codex_session_tab_ref(&app, tab)
            .pending_first_send
            .is_some()
        {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
        }
        assert_eq!(app.composer.prompt_history, ["previous", "first follow-up"]);
        for _ in 0..2 {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
        assert_eq!(app.composer.prompt, "second follow-up");
        app.composer.clear_prompt();
        options.prompt = "second follow-up".into();
        if provider == HarnessKind::Codex {
            options.harness_options.model = Some("gpt-6.3-astra".into());
            app.composer.popover = Some(ComposerPopover::Speed { selected: 2 });
            app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            options.harness_options.codex_service_tier = app
                .interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Default)
                .codex_service_tier;
        }
        app.submit_focused_codex_session_turn(options.clone(), &tx);
        assert_eq!(codex_session_tab_ref(&app, tab).queued_turns.len(), 1);
        while codex_session_tab_ref(&app, tab).status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
        }
        assert!(
            app.error_message.is_none(),
            "{provider:?} {:?}",
            app.error_message
        );
        let chat = key.load(&root).unwrap().unwrap();
        assert_eq!(chat.turns.len(), 2);
        assert!(
            chat.turns
                .iter()
                .all(|t| t.status == InteractiveSessionTurnStatus::Completed)
        );
        if provider == HarnessKind::Codex {
            assert_eq!(chat.ask.as_ref().unwrap().settings.codex_service_tier, None);
        }
        assert_eq!(chat.ask.unwrap().notices.len(), 1);
        assert!(
            store.try_acquire_execution_lock().unwrap().is_some(),
            "{provider:?} still owns the task after completing both replies"
        );
        let owner = codex_session_tab_ref(&app, tab).codex_process_owner.clone();
        options.prompt = "disconnect".into();
        app.submit_focused_codex_session_turn(options, &tx);
        if provider == HarnessKind::Codex {
            assert!(Arc::ptr_eq(
                owner.as_ref().unwrap(),
                codex_session_tab_ref(&app, tab)
                    .codex_process_owner
                    .as_ref()
                    .unwrap()
            ));
        }
        assert!(
            codex_session_tab_ref(&app, tab).status.is_running(),
            "{provider:?} {:?}",
            app.error_message
        );
        while codex_session_tab_ref(&app, tab).status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
        }
        assert_eq!(
            key.load(&root).unwrap().unwrap().status,
            InteractiveSessionStatus::Failed
        );
        let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
        let requests: Vec<serde_json::Value> = log
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        let prompts: Vec<_> = requests
            .iter()
            .filter(|r| matches!(r["method"].as_str(), Some("turn/start" | "session/prompt")))
            .collect();
        assert_eq!(prompts.len(), 3, "{log}");
        assert!(prompts[0].to_string().contains("Saved answer"));
        assert!(!prompts[1].to_string().contains("Saved answer"));
        assert_eq!(
            requests
                .iter()
                .filter(|r| matches!(
                    r["method"].as_str(),
                    Some("thread/resume" | "session/resume")
                ))
                .count(),
            3
        );
        if provider == HarnessKind::Codex {
            assert_eq!(prompts[0]["params"]["model"], "gpt-5.3-codex");
            assert_eq!(prompts[1]["params"]["model"], "gpt-6.3-astra");
            assert!(requests.iter().all(|r| r["method"] != "config/read"));
            let calls = requests
                .iter()
                .filter(|r| {
                    matches!(
                        r["method"].as_str(),
                        Some("thread/start" | "thread/resume" | "turn/start")
                    )
                })
                .collect::<Vec<_>>();
            // The expired resume and its replacement both belong to the first turn.
            assert_eq!(calls[0]["method"], "thread/resume");
            assert_eq!(calls[1]["method"], "thread/start");
            for (thread, turn) in [(0, 2), (1, 2), (3, 4), (5, 6)] {
                let config = &calls[thread]["params"]["config"];
                let params = &calls[turn]["params"];
                let settings = &params["collaborationMode"]["settings"];
                let effort = params["effort"].as_str().unwrap();
                assert_eq!(config["model_reasoning_effort"], effort);
                assert_eq!(settings["reasoning_effort"], effort);
            }
            let speeds = calls
                .iter()
                .map(|r| r["params"].get("serviceTier").unwrap().clone())
                .collect::<Vec<_>>();
            assert_eq!(
                speeds,
                [
                    json!(null),
                    json!(null),
                    json!(null),
                    json!("ultrafast"),
                    json!("ultrafast"),
                    json!("ultrafast"),
                    json!("ultrafast"),
                ]
            );
            assert_eq!(
                chat.turns[0].requested_service_tier.as_deref(),
                Some("standard")
            );
            assert_eq!(
                chat.turns[1].requested_service_tier.as_deref(),
                Some("ultrafast")
            );
            assert_eq!(
                chat.turns[1].effective_service_tier.as_deref(),
                Some("priority")
            );
            for p in prompts {
                assert_eq!(p["params"]["approvalPolicy"], "never");
                assert_eq!(p["params"]["sandboxPolicy"]["type"], "readOnly");
                assert_eq!(p["params"]["cwd"], root.as_str());
            }
        }
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
        app.error_message = None;
        app.submit_focused_codex_session_turn(codex_launch_options("cancel"), &tx);
        assert!(app.confirm_acp_stop(tab));
        assert!(matches!(
            app.confirmation,
            Some((_, ConfirmAction::StopAcpTurn { .. }))
        ));
        app.stop_codex_session_turn(tab);
        while codex_session_tab_ref(&app, tab).status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
        }
        assert_eq!(
            key.load(&root).unwrap().unwrap().status,
            InteractiveSessionStatus::Killed
        );
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Completed);
        drop(app);
        let mut reopened = test_app(root.clone());
        reopened.continue_ask(id);
        let transcript = codex_session_tab_ref(&reopened, reopened.active_tab_id().unwrap())
            .semantic_transcript
            .iter()
            .map(TranscriptEvent::body)
            .collect::<String>();
        for part in ["Saved answer", "Reply failed.", "Reply stopped."] {
            assert_eq!(transcript.matches(part).count(), 1, "{transcript}");
        }
        let reply = if provider == HarnessKind::Codex {
            "Codex reply"
        } else {
            "ACP reply"
        };
        assert_eq!(transcript.matches(reply).count(), 2, "{transcript}");
    }
}

#[test]
fn explain_continuation_preserves_recorded_selection_and_restores_explain_speed() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{"roles":{"explain":"quick"},"harness_profiles":{"quick":{"harness":"codex","codex_service_tier":"fast"}}}"#,
    );
    let (id, _) = write_completed_ask_task(&root, "ask", "Question", "Answer");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut source = TaskMetadata::new("failed", root.clone(), None, TaskKind::Workflow, 1);
    source.status = TaskStatus::Failed;
    let mut metadata = store.read_metadata().unwrap();
    metadata.runtime_options = Some(TaskOptions::for_diagnostic(
        crate::diagnostic::Origin::workflow(&source).unwrap(),
    ));
    let mut invocation = dashboard_harness_invocation_audit(
        "ask",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        Default::default(),
    );
    invocation.role = Some(HarnessRole::Explain);
    invocation.actual.as_mut().unwrap().service_tier = Some("standard".into());
    metadata.steps[0].latest_harness_invocation =
        Some(StepHarnessInvocationSummary::from(&invocation));
    store.replace_metadata(&metadata).unwrap();
    for restart in [false, true] {
        let mut app = test_app(root.clone());
        app.continue_ask(id);
        assert!(app.focused_ask().is_some(), "{:?}", app.error_message);
        if !restart {
            assert_eq!(
                app.composer.active_target_config().codex_service_tier,
                Some(CodexServiceTierOverride::Standard)
            );
            assert_eq!(app.composer_role_speed(), CodexServiceTierOverride::Fast);
            app.composer.popover = Some(ComposerPopover::Speed { selected: 1 });
            app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        let options =
            app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Plan);
        assert_eq!(options.codex_speed(), CodexServiceTierOverride::Fast);
        assert_eq!(options.model.as_deref(), Some("gpt-5.3-codex"));
        assert!(!options.full_access_requested());
    }
}

#[test]
fn ask_inherits_successful_invocation_and_resumes_usage_and_local_settings() {
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Question", "Answer");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut invocation = dashboard_harness_invocation_audit(
        "ask",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 500,
            ..Default::default()
        },
    );
    invocation.role = Some(HarnessRole::WorkflowAsk);
    invocation.cwd = worktree_pool_root(&root).join("released");
    let actual = invocation.actual.as_mut().unwrap();
    actual.thread_id = Some("retained".into());
    actual.effort = Some("high".into());
    invocation.requested_effort = Some("xhigh".into());
    actual.service_tier = Some("ultrafast".into());
    invocation
        .request_usage
        .push(crate::artifacts::RequestUsageRecord {
            thread_id: Some("retained".into()),
            input_tokens: 500,
            cumulative_watermark: Some(crate::artifacts::RequestUsageWatermark {
                input_tokens: 500,
                ..Default::default()
            }),
            ..Default::default()
        });
    let mut metadata = store.read_metadata().unwrap();
    metadata.steps[0].latest_harness_invocation =
        Some(StepHarnessInvocationSummary::from(&invocation));
    metadata.steps[0].usage = invocation.usage;
    metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::days(10);
    store.replace_metadata(&metadata).unwrap();
    let mut app = test_app(root.clone());
    app.dashboard_max_age_hours = 1;
    assert_eq!(app.archived_task_cards().len(), 1);
    let global = app.composer.config();
    app.continue_ask(id);
    let key = app.focused_ask().unwrap();
    let tab = codex_session_tab_ref(&app, app.active_tab_id().unwrap());
    assert_eq!(tab.cwd, root);
    assert_eq!(tab.thread_id.as_deref(), Some("retained"));
    assert_eq!(app.dashboard_cards().len(), 1);
    assert!(app.archived_task_cards().is_empty());
    let cutoff = OffsetDateTime::now_utc() - time::Duration::days(1);
    assert_eq!(
        crate::task_runner::cleanup_tasks_older_than(&root, cutoff).unwrap(),
        0
    );
    assert!(key.dir(&root).join("session.json").is_file());
    let settings =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Default);
    assert_eq!(settings.effort.as_deref(), Some("xhigh"));
    assert_eq!(
        settings.codex_service_tier,
        Some(CodexServiceTierOverride::UltraFast)
    );
    app.composer.popover = Some(ComposerPopover::Speed { selected: 0 });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.composer.active_target_config().codex_service_tier, None);
    assert_eq!(settings.codex_sandbox, Some(CodexSandboxMode::ReadOnly));
    assert!(!settings.full_access_requested());
    let usage = key.prior_usage(&root).unwrap();
    let mut tracker = crate::harness_adapters::CodexUsageTracker::seeded_from(&usage);
    tracker.observe_notification("thread/tokenUsage/updated",&json!({"threadId":"retained","tokenUsage":{"total":{"inputTokens":550,"outputTokens":12,"cachedInputTokens":0}}}));
    assert_eq!(tracker.snapshot().tokens_read, 50);
    app.composer
        .targets
        .get_mut(&InteractiveHarness::Codex)
        .unwrap()
        .model = Some("gpt-6.3-astra".into());
    app.persist_composer_config();
    app.open_core_tab(MainView::Dashboard);
    assert_eq!(app.composer.config(), global);
    drop(app);
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    app.open_selected_dashboard_task();
    assert_eq!(app.composer.active_target_config().codex_service_tier, None);
    assert_eq!(
        app.composer.active_target_config().model.as_deref(),
        Some("gpt-6.3-astra")
    );
}

#[test]
fn retry_keeps_earlier_output_chat_and_combines_both_histories() {
    let (_temp, root) = temp_git_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "First result");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut app = test_app(root.clone());
    for sequence in 1..=2 {
        if sequence == 2 {
            let mut metadata = store.read_metadata().unwrap();
            metadata.steps[0].attempts = 2;
            let now = OffsetDateTime::now_utc();
            metadata.record_step_execution_start("ask", 2, now);
            metadata.complete_step_execution(2, now);
            store.replace_metadata(&metadata).unwrap();
            store
                .write_markdown_artifact("ask", "Second result")
                .unwrap();
            app.refresh_tasks();
        }
        app.continue_ask(id);
        let key = app.focused_ask().unwrap();
        assert_eq!(key.sequence, sequence);
        let mut chat = key.load(&root).unwrap().unwrap();
        let index = chat.push_running_turn(Some("gpt-5.3-codex".into()), None);
        chat.ask
            .as_mut()
            .unwrap()
            .launches
            .insert(index, codex_launch_options("Follow-up"));
        chat.mark_terminal(InteractiveSessionStatus::Completed);
        chat.turns[0].usage.tokens_read = u64::from(sequence) * 10000;
        fs::write(
            ask_turn_paths(&key.dir(&root), index).markdown,
            encode_transcript_event(&TranscriptEvent::agent(format!("Reply {sequence}"))).unwrap(),
        )
        .unwrap();
        save_interactive_session(&root, &chat).unwrap();
        app.close_active_tab();
    }
    drop(app);
    let mut app = test_app(root.clone());
    assert_eq!(app.dashboard_cards().len(), 1);
    assert_eq!(app.asks_for_task(id).count(), 2);
    app.refresh_chart_cache();
    let chart = app.charts.cached_aggregation().unwrap();
    assert_eq!(chart.totals.usage.tokens_read, 30000);
    assert_eq!(chart.step_cost_time.len(), 1);
    let tab = app.open_dashboard_task_output_tab(id).unwrap();
    let first = first_execution_folder(&mut app, tab);
    app.activate_task_output_index(tab, first);
    app.continue_task_output(tab);
    let first = app.focused_ask().unwrap();
    assert_eq!(first.sequence, 1);
    let mut options = codex_launch_options("Which?");
    first.saved_context(&root, &mut options).unwrap();
    for expected in ["First result", "Reply 1"] {
        assert!(options.prompt.contains(expected));
    }
    assert!(!options.prompt.contains("Second result"));
    assert!(!options.prompt.contains("Reply 2"));
    let cutoff = OffsetDateTime::now_utc() + time::Duration::days(1);
    assert_eq!(
        crate::task_runner::cleanup_tasks_older_than(&root, cutoff).unwrap(),
        1
    );
    assert!(!first.dir(&root).exists());
}

#[test]
fn antigravity_observed_label_becomes_base_model_and_effort() {
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "Answer");
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let mut invocation = dashboard_harness_invocation_audit(
        "ask",
        1,
        HarnessInvocationStatus::Completed,
        "Gemini 4 Neon (High)",
        Default::default(),
    );
    invocation.harness = HarnessKind::Antigravity;
    invocation.requested_effort = Some("Low".into());
    metadata.steps[0].latest_harness_invocation =
        Some(StepHarnessInvocationSummary::from(&invocation));
    store.replace_metadata(&metadata).unwrap();
    let mut app = test_app(root);
    app.continue_ask(id);
    let options = app.composer.active_target_config();
    assert_eq!(options.model.as_deref(), Some("Gemini 4 Neon"));
    assert_eq!(options.effort.as_deref(), Some("High"));
}

#[tokio::test]
async fn thread_effort_rejection_stops_chat_without_retry_or_replacement() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for method in ["thread/start", "thread/resume"] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut options = codex_launch_options("test");
        options.harness_options.model = Some("reject-effort".into());
        options.harness_options.effort = Some("medium".into());
        if method == "thread/resume" {
            let (id, _) = write_completed_ask_task(&root, "ask", "Original", "First result");
            app.continue_ask(id);
            let tab = app.active_tab_id().unwrap();
            app.codex_session_tab_mut_by_id(tab).unwrap().thread_id = Some("saved".into());
            app.submit_focused_codex_session_turn(options, &tx);
        } else {
            app.open_native_chat(InteractiveHarness::Codex, options, &tx, None);
        }
        let tab = app.active_tab_id().unwrap();
        while codex_session_tab_ref(&app, tab).status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
        }
        let error = app.error_message.unwrap();
        assert!(error.contains("unsupported effort"), "{error}");
        assert!(error.contains("reject-effort") && error.contains("medium"));
        assert!(!error.contains("hidden"));
        let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
        assert_eq!(log.matches(method).count(), 1);
        let starts = log.matches("thread/start").count();
        assert_eq!(starts + log.matches("thread/resume").count(), 1);
        assert!(!log.contains("turn/start"));
    }
}

#[tokio::test]
async fn ask_speed_rejection_on_resume_surfaces_without_starting_another_thread() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "First result");
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let tab = app.active_tab_id().unwrap();
    app.codex_session_tab_mut_by_id(tab).unwrap().thread_id = Some("reject-speed".into());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("follow-up");
    options.harness_options.codex_service_tier = Some(CodexServiceTierOverride::UltraFast);
    app.submit_focused_codex_session_turn(options, &tx);
    while codex_session_tab_ref(&app, tab).status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    let error = app.error_message.unwrap();
    assert!(error.contains("unsupported serviceTier"), "{error}");
    let mut reopened = test_app(root.clone());
    reopened.continue_ask(id);
    assert!(
        !reopened
            .focused_chat()
            .unwrap()
            .semantic_transcript
            .iter()
            .filter_map(native_prompt_text)
            .any(|text| text == "follow-up")
    );
    let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    assert_eq!(log.matches("thread/resume").count(), 1);
    assert!(!log.contains("thread/start") && !log.contains("turn/start"));
}

#[tokio::test]
async fn failed_resume_replaces_worker_and_interruption_preserves_final_watermark() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "First result");
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let tab = app.active_tab_id().unwrap();
    let key = app.focused_ask().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    for (thread, prompt) in [
        ("vanished", "first"),
        ("mismatch", "interrupt-me"),
        ("saved", "terminal-only"),
    ] {
        app.codex_session_tab_mut_by_id(tab).unwrap().thread_id = Some(thread.into());
        app.submit_focused_codex_session_turn(codex_launch_options(prompt), &tx);
        let mut interrupted = false;
        let mut readings = Vec::new();
        while codex_session_tab_ref(&app, tab).status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
            let context = codex_session_tab_ref(&app, tab).progress.context;
            if readings.last().copied().flatten() != context {
                readings.push(context);
            }
            if prompt == "interrupt-me"
                && !interrupted
                && app
                    .ask_for_task(id)
                    .unwrap()
                    .turns
                    .last()
                    .unwrap()
                    .usage
                    .tokens_read
                    == 100
            {
                interrupted = true;
                app.stop_codex_session_turn(tab);
            }
        }
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        if prompt == "terminal-only" {
            let percentages: Vec<_> = readings
                .into_iter()
                .map(|reading| reading.and_then(|ctx| ctx.percent()))
                .collect();
            assert_eq!(percentages, [Some(80), None, Some(30), None, Some(42)]);
            let progress = &codex_session_tab_ref(&app, tab).progress;
            assert_eq!(progress.entries[0].text, "Check output");
        }
    }
    let chat = key.load(&root).unwrap().unwrap();
    assert_eq!(chat.ask.unwrap().notices.len(), 2);
    assert_eq!(chat.turns[1].status, InteractiveSessionTurnStatus::Killed);
    assert_eq!(chat.turns[1].usage.tokens_read, 120);
    assert_eq!(chat.turns[2].usage.tokens_read, 20);
    assert_eq!(chat.turns[2].usage.tokens_written, 3);
    let mut options = codex_launch_options("next");
    key.saved_context(&root, &mut options).unwrap();
    assert_eq!(options.prompt.matches("Terminal answer").count(), 1);
    assert_eq!(options.prompt.matches("Codex reply").count(), 1);
    assert!(!options.prompt.contains("interrupt-me"));
}

#[tokio::test]
async fn codex_async_ask_question_survives_completion_race_and_stays_read_only() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let (id, _) = write_completed_ask_task(&root, "ask", "Original", "First result");
    let mut app = test_app(root.clone());
    app.continue_ask(id);
    let tab = app.active_tab_id().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut launch = codex_launch_options("async-ask-probe");
    launch.preset = InteractivePreset::Plan;
    app.submit_focused_codex_session_turn(launch, &tx);
    let mut answered = false;
    while codex_session_tab_ref(&app, tab).status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        if let Some(q) = &codex_session_tab_ref(&app, tab).pending_question {
            assert!(!answered);
            assert_eq!(q.question, "Which color?");
            app.drain_codex_session_output_buffer(tab);
            assert_eq!(
                codex_session_tab_ref(&app, tab)
                    .semantic_transcript
                    .iter()
                    .filter(|event| event.body() == "ETA five minutes")
                    .count(),
                1
            );
            answered = true;
            let answer = HarnessLiveAnswer {
                selected_index: 1,
                selected_indices: Vec::new(),
                notes: None,
                answer: json!({}),
            };
            app.answer_codex_session_user_question(tab, 1, answer, "Green")
                .unwrap();
        }
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert!(answered);
    let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    let turns: Vec<serde_json::Value> = log
        .lines()
        .filter(|l| l.contains("turn/start"))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(turns.len(), 2);
    for turn in &turns {
        let params = &turn["params"];
        assert_eq!(params["collaborationMode"]["mode"], "plan");
        assert_eq!(
            params["effort"],
            params["collaborationMode"]["settings"]["reasoning_effort"]
        );
        assert_eq!(params["approvalPolicy"], "never");
        assert_eq!(params["sandboxPolicy"]["type"], "readOnly");
    }
    let params = &turns[1]["params"];
    assert_eq!(params["approvalPolicy"], "never");
    assert_eq!(params["sandboxPolicy"]["type"], "readOnly");
    assert!(params["input"].to_string().contains("Green"));
    assert!(!params["input"].to_string().contains("First result"));
    drop(app);
    let mut reopened = test_app(root);
    reopened.continue_ask(id);
    let text = reopened
        .focused_chat()
        .unwrap()
        .semantic_transcript
        .iter()
        .map(TranscriptEvent::body)
        .collect::<String>();
    for expected in ["ETA five minutes", "Which color?", "Green", "Codex reply"] {
        assert_eq!(text.matches(expected).count(), 1, "{text}");
    }
}

#[tokio::test]
async fn clarification_and_final_answer_survive_restart_for_both_providers() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for provider in [HarnessKind::Codex, HarnessKind::Antigravity] {
        let (_temp, root) = temp_root();
        let (id, _) = write_completed_ask_task(&root, "ask", "Original", "First result");
        let store = ArtifactStore::open(&root, id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.steps[0].harness = Some(provider);
        store.replace_metadata(&metadata).unwrap();
        let mut app = test_app(root.clone());
        app.continue_ask(id);
        let tab = app.active_tab_id().unwrap();
        let key = app.focused_ask().unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        // A prepared fallback is not resumable until the provider gets context.
        let mut failed = codex_launch_options("disconnect");
        if provider == HarnessKind::Antigravity {
            failed.image_attachments.push(HarnessImageAttachment {
                name: "missing".into(),
                path: root.join("missing.png"),
                mime_type: "image/png".into(),
                width: 1,
                height: 1,
                size_bytes: 1,
            });
        }
        app.composer.set_prompt("disconnect".into());
        app.submit_focused_codex_session_turn(failed, &tx);
        app.composer.clear_prompt();
        while codex_session_tab_ref(&app, tab).status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
        }
        assert!(app.error_message.take().is_some());
        assert!(codex_session_tab_ref(&app, tab).thread_id.is_none());
        if provider == HarnessKind::Codex {
            assert!(!app.composer.has_chat_input());
            assert!(app.composer.failed_inputs.is_empty());
            assert!(
                app.focused_chat()
                    .unwrap()
                    .semantic_transcript
                    .iter()
                    .any(|e| native_prompt_text(e) == Some("disconnect"))
            );
        } else {
            assert_eq!(app.composer.prompt, "disconnect");
            app.composer.clear_prompt();
        }
        let prior = key.load(&root).unwrap().unwrap().ask.unwrap();
        assert!(prior.thread_id.is_none());
        assert_eq!(prior.first_turn, 0);
        if provider == HarnessKind::Antigravity {
            assert!(!key.acp_resume(&root, &root).unwrap());
        }
        app.submit_focused_codex_session_turn(codex_launch_options("clarification"), &tx);
        while codex_session_tab_ref(&app, tab).status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
            if let Some(q) = &codex_session_tab_ref(&app, tab).pending_question {
                let answer = HarnessLiveAnswer {
                    selected_index: 0,
                    selected_indices: Vec::new(),
                    notes: Some(r#"{"choice":"blue"}"#.into()),
                    answer: json!({"acpRequest":crate::acp::question_request_token(&q.question), "answer":"blue"}),
                };
                app.composer.set_prompt("also include green".into());
                assert!(
                    app.try_steering(codex_launch_options("also include green"))
                        .unwrap()
                );
                app.composer.clear_prompt();
                app.answer_codex_session_user_question(tab, 2, answer, "blue")
                    .unwrap();
            }
        }
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
        while app.current_reply().is_none() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        // The shim appends the steering response to the same ACP message.
        let expected = if provider == HarnessKind::Codex {
            "Final answer"
        } else {
            "Final answerACP reply"
        };
        assert_eq!(&*app.current_reply().unwrap().1.text, expected);
        let mut sent = log.lines().filter(|line| line.contains("clarification"));
        assert!(sent.next().unwrap().contains("First result"));
        assert!(sent.next().is_none());
        drop(app);
        let mut app = test_app(root.clone());
        app.continue_ask(id);
        let text = codex_session_tab_ref(&app, app.active_tab_id().unwrap())
            .semantic_transcript
            .iter()
            .map(TranscriptEvent::body)
            .collect::<String>();
        let mut options = codex_launch_options("next");
        key.saved_context(&root, &mut options).unwrap();
        if provider == HarnessKind::Codex {
            assert_eq!(text.matches("disconnect").count(), 1);
            assert!(text.contains("Delivery uncertain"));
            assert!(!options.prompt.contains("disconnect"));
        }
        assert!(text.find("also include green").unwrap() < text.find("Final answer").unwrap());
        let mut record = key.load(&root).unwrap().unwrap();
        let turn = record.turns.last_mut().unwrap();
        let mut late = turn.steering[0].clone();
        late.id = uuid::Uuid::new_v4();
        late.launch.prompt = "after the reply".into();
        late.position = 10000;
        turn.steering.push(late);
        save_interactive_session(&root, &record).unwrap();
        let mut rebuilt = codex_launch_options("next");
        key.saved_context(&root, &mut rebuilt).unwrap();
        assert!(
            rebuilt.prompt.find("Final answer").unwrap()
                < rebuilt.prompt.find("after the reply").unwrap()
        );
        for expected in ["blue", "Final answer", "also include green"] {
            assert_eq!(text.matches(expected).count(), 1, "{provider:?}: {text}");
            assert_eq!(
                options.prompt.matches(expected).count(),
                1,
                "{}",
                options.prompt
            );
        }
        let turn = record.turns.last().unwrap();
        let path = ask_turn_paths(&key.dir(&root), turn.index).markdown;
        let load = |record| {
            crate::tui::reply::ResolvedReply::load(
                uuid::Uuid::new_v4(),
                turn.turn_generation.unwrap(),
                &root,
                &path,
                record,
            )
        };
        assert_eq!(&*load(&record).unwrap().text, expected);
        let mut failed = record.clone();
        failed.turns.last_mut().unwrap().status = InteractiveSessionTurnStatus::Failed;
        assert!(load(&failed).is_none());
        fs::rename(&path, path.with_extension("partial")).unwrap();
        assert!(load(&record).is_none());
    }
}
