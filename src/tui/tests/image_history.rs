use super::*;
use crate::git::GitRepo;
use crate::tui::image_history::{ImageStore, METHOD, Provenance};

fn fixture() -> Vec<u8> {
    let mut output = io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(5, 5)
        .write_to(&mut output, image::ImageFormat::Png)
        .unwrap();
    output.into_inner()
}

#[test]
fn image_history_subdirectory_images_stay_inside_authorized_roots() {
    let (_temp, root) = temp_git_root();
    let (task, _) = write_completed_ask_task(&root, "ask", "question", "answer");
    let store = ArtifactStore::open(&root, task).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let repo = GitRepo::require(&root).unwrap();
    let slot = repo.acquire_pooled_worktree(task, "ask").unwrap();
    metadata.target = root.join("subdir");
    metadata.steps[0].worktree = Some(slot.clone());
    let report = root.join(".forgra/reports/chart.png");
    for dir in [
        &metadata.target,
        &slot.join("subdir"),
        &slot.join("assets"),
        report.parent().unwrap(),
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    store.replace_metadata(&metadata).unwrap();
    let images =
        ImageStore::execution(&store, "ask", metadata.step_executions[0].sequence).unwrap();
    let chart = slot.join("assets/chart.png");
    fs::write(&chart, fixture()).unwrap();
    fs::write(&report, fixture()).unwrap();
    fs::write(root.join("outside.png"), fixture()).unwrap();
    fs::write(root.join(".forgra/tasks/private.png"), fixture()).unwrap();
    fs::write(slot.parent().unwrap().join("outside.png"), fixture()).unwrap();
    let capture = images.markdown(
        "message".into(),
        "![chart](../assets/chart.png) ![report](.forgra/reports/chart.png)",
    );
    assert_eq!(capture.current.len(), 2);
    for id in capture.current {
        assert_eq!(images.resolve(id).unwrap().bytes, fixture());
    }
    for allowed in [
        "%2e%2e/assets/chart.png",
        "./.forgra/reports/chart.png",
        report.as_str(),
        chart.as_str(),
    ] {
        assert_eq!(images.legacy(allowed.into()).unwrap().bytes, fixture());
    }
    for denied in [
        "../../outside.png",
        "../%2e%2e/outside.png",
        ".forgra/reports/../tasks/private.png",
        ".forgra/reports/../../outside.png",
    ] {
        assert!(images.legacy(denied.into()).is_err(), "{denied}");
    }
}

#[test]
fn image_history_executions_recheck_pool_and_ask_ownership() {
    let (_temp, root) = temp_git_root();
    let (task, _) = write_completed_ask_task(&root, "ask", "question", "answer");
    let store = ArtifactStore::open(&root, task).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let sequence = metadata.step_executions[0].sequence;
    let repo = GitRepo::require(&root).unwrap();
    let slot = repo.acquire_pooled_worktree(task, "ask").unwrap();
    metadata.steps[0].worktree = Some(slot.clone());
    store.replace_metadata(&metadata).unwrap();
    let images = ImageStore::execution(&store, "ask", sequence).unwrap();
    let file = slot.join("photo");
    fs::write(&file, fixture()).unwrap();
    let capture = images.markdown("message".into(), "![image](photo)");
    let id = capture.events[0].item_id().unwrap().parse().unwrap();
    let mut events = images.answer_events(capture.text).unwrap();
    assert_eq!(events, capture.events);
    assert_eq!(images.resolve(id).unwrap().bytes, fixture());
    assert!(
        ImageStore::execution(&store, "plan", sequence)
            .unwrap()
            .resolve(id)
            .is_err()
    );
    assert!(
        ImageStore::execution(&store, "ask", sequence + 1)
            .unwrap()
            .resolve(id)
            .is_err()
    );
    let mut app = test_app(root.clone());
    app.continue_ask(task);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root).unwrap().unwrap();
    let turn = record.push_running_turn(None, None);
    record.mark_turn_running(Some(turn), 99);
    save_interactive_session(&root, &record).unwrap();
    let continuation = ImageStore::turn(&root, record.id, turn, 99, Some(key));
    assert!(continuation.resolve(id).is_err());
    assert!(continuation.legacy("photo".into()).is_err());
    assert!(continuation.legacy(file.to_string()).is_err());
    fs::write(root.join("new"), fixture()).unwrap();
    let capture = continuation.markdown("answer".into(), "![photo](new)");
    let copy = capture.events[0].item_id().unwrap().parse().unwrap();
    assert_eq!(continuation.resolve(copy).unwrap().bytes, fixture());
    assert!(images.resolve(copy).is_err());
    repo.release_pooled_worktree(&slot, task, "ask").unwrap();
    assert!(images.legacy("photo".into()).is_err());
    let other = uuid::Uuid::new_v4();
    assert_eq!(repo.acquire_pooled_worktree(other, "ask").unwrap(), slot);
    fs::write(&file, fixture()).unwrap();
    assert!(images.legacy("photo".into()).is_err());
    assert!(images.legacy(file.to_string()).is_err());
    assert_eq!(images.resolve(id).unwrap().provenance, Provenance::Saved);
    assert_eq!(continuation.legacy("new".into()).unwrap().bytes, fixture());

    let (plan, _) = write_completed_markdown_result_task(
        &root,
        "plan_implement_review",
        "plan",
        "follow-up",
        "plan",
    );
    let dest =
        ImageStore::execution(&ArtifactStore::open(&root, plan).unwrap(), "plan", 1).unwrap();
    let source = json!({"session_id":record.id,"ask":key,"turns":[{"index":turn,"generation":99}]});
    events.extend(capture.events);
    let proposal = format!("Use ![original](forgra:image/{id})");
    dest.import(&root, &source, &proposal, &events).unwrap();
    let plan_store = ArtifactStore::open(&root, plan).unwrap();
    let manifest: serde_json::Value = read_json(
        plan_store
            .execution(1)
            .unwrap()
            .root()
            .join("images/manifest.json"),
    )
    .unwrap();
    assert_eq!(manifest["entries"][0]["id"], id.to_string());
    assert_eq!(dest.resolve(id).unwrap().bytes, fixture());
    assert_eq!(dest.resolve(copy).unwrap().bytes, fixture());
}

#[test]
fn image_history_import_independent_after_cleanup() {
    let (_temp, root) = temp_git_root();
    let (task, _) = write_completed_markdown_result_task(
        &root,
        "plan_implement_review",
        "plan",
        "request",
        "plan",
    );
    let store = ArtifactStore::open(&root, task).unwrap();
    let sequence = store.read_metadata().unwrap().step_executions[0].sequence;
    let dest = ImageStore::execution(&store, "plan", sequence).unwrap();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Plan".into(),
        root.clone(),
        None,
        vec![],
        vec![],
        1,
    );
    let turn = record.push_running_turn(None, None);
    record.mark_turn_running(Some(turn), 42);
    save_interactive_session(&root, &record).unwrap();
    let images = ImageStore::turn(&root, record.id, turn, 42, None);
    fs::write(root.join("diagram"), fixture()).unwrap();
    let early = images.markdown("early".into(), "![earlier](diagram)");
    let old = images.markdown("referenced".into(), "![old](diagram)");
    let old_id = old.events[0].item_id().unwrap();
    let latest = record.push_running_turn(None, None);
    record.mark_turn_running(Some(latest), 43);
    record.turns.last_mut().unwrap().reply =
        Some(crate::tui::interactive_sessions::ReplyMarker::Message {
            boundary: 1,
            bytes: 1,
            digest: [0; 32],
            proposal: true,
            source: crate::tui::interactive_sessions::ReplySource::Assistant {
                key: "proposal".into(),
                revision: 1,
            },
        });
    save_interactive_session(&root, &record).unwrap();
    let images = ImageStore::turn(&root, record.id, latest, 43, None);
    let capture = images.markdown(
        "proposal".into(),
        &format!("![plan](diagram) mentions draft ![old](forgra:image/{old_id})"),
    );
    let mut changed = fixture();
    changed.push(0);
    fs::write(root.join("diagram"), changed).unwrap();
    let later = images.markdown("later".into(), "![later](diagram)");
    let id = capture.events[0].item_id().unwrap().parse().unwrap();
    let source = json!({"session_id":record.id,"turns":[{"index":turn,"generation":42},{"index":latest,"generation":43}]});
    let events = [early.events, old.events, capture.events, later.events].concat();
    dest.import(&root, &source, &capture.text, &events).unwrap();
    let manifest: serde_json::Value = read_json(
        store
            .execution(sequence)
            .unwrap()
            .root()
            .join("images/manifest.json"),
    )
    .unwrap();
    assert_eq!(manifest["entries"][0]["message"], "proposal");
    assert_eq!(manifest["entries"][1]["message"], "referenced");
    assert_eq!(manifest["entries"][2]["message"], "later");
    assert_eq!(manifest["entries"][4]["message"], "early");
    cleanup_interactive_session(&root, record.id).unwrap();
    fs::remove_file(root.join("diagram")).unwrap();
    assert_eq!(dest.resolve(id).unwrap().bytes, fixture());
    crate::task_runner::cleanup_task(&root, task).unwrap();
    assert!(!store.root().exists());
}

#[test]
fn image_history_cold_and_warm_typing_and_render_are_disk_free() {
    let (_temp, root) = temp_root();
    let (_owner, store) = crate::tui::image_history::tests::session();
    let mut direct = crate::tui::image_history::DirectImages::default();
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, fixture());
    let event = direct
        .acp(
            &store,
            "OpenCode",
            &json!({"type":"image","data":data,"mimeType":"image/png"}),
            0,
        )
        .unwrap();
    let capture = store.markdown(
        "reply".into(),
        &format!("Before ![diagram](data:image/png;base64,{data}) after"),
    );
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Images");
    session.semantic_transcript = vec![event, TranscriptEvent::agent(capture.text)];
    session.semantic_transcript.extend(capture.events);
    session.semantic_transcript_version = 1;
    push_chat_fold_session(&mut app, session);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        app.handle_composer_paste_text("![draft](missing.png)");
        let text = buffer_to_text(&render_to_buffer(&mut app, 110, 32));
        assert!(text.contains("Before") && text.contains("after"), "{text}");
        assert!(!text.contains(METHOD), "{text}");
        app.composer.clear_prompt();
    }
}

async fn expect_model_image(
    app: &mut TuiApp,
    tx: &mpsc::UnboundedSender<TuiMessage>,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
) {
    app.runtime_tx = Some(tx.clone());
    app.icon_mode = crate::tui::config::IconMode::Unicode;
    app.images.mode = crate::tui::config::ModelImages::Blocks;
    for _ in 0..4 {
        let buffer = render_to_buffer(app, 120, 46);
        if text_position(&buffer, "▀").is_some() {
            return;
        }
        let msg = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap_or_else(|_| panic!("No image publication in {}", buffer_to_text(&buffer)))
            .unwrap();
        app.handle_tui_message_with_sender(msg, tx);
    }
    assert!(text_position(&render_to_buffer(app, 120, 46), "▀").is_some());
}

#[tokio::test]
async fn image_history_chat_only_reopens_and_next_prompt_contains_no_output_images() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let data = STANDARD.encode(fixture());
    for harness in [InteractiveHarness::Codex, InteractiveHarness::Antigravity] {
        let (_temp, root) = temp_root();
        let frame = if harness == InteractiveHarness::Codex {
            json!({"method":"turn/completed","params":{"threadId":"saved","turn":{
                "id":"reply","status":"completed","items":[
                    {"type":"imageGeneration","status":"completed","id":"first","result":data}
                ]
            }}})
        } else {
            json!({"method":"session/update","params":{"sessionId":"saved","update":{
                "sessionUpdate":"agent_message_chunk",
                "content":{"type":"image","mimeType":"image/png","data":data}
            }}})
        };
        fs::write(root.join("report-cwd"), "").unwrap();
        fs::write(root.join("image-output"), frame.to_string()).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        let mut app = test_app(root.clone());
        app.open_native_chat(harness, codex_launch_options("probe-images"), &tx, None);
        while app.focused_chat().unwrap().status.is_running() || app.current_reply().is_none() {
            let message = tokio::time::timeout(std::time::Duration::from_secs(6), rx.recv())
                .await
                .unwrap_or_else(|_| panic!("initial {harness:?} {:?}", app.error_message))
                .unwrap();
            app.handle_tui_message_with_sender(message, &tx);
            assert!(
                app.error_message.is_none(),
                "{harness:?} {:?}",
                app.error_message
            );
        }
        expect_model_image(&mut app, &tx, &mut rx).await;
        let (tab, reply) = app.current_reply().unwrap();
        let written = reply.text.clone();
        assert!(written.starts_with("![Image](forgra:image/"));
        app.copy_reply(tab, reply.request, &tx);
        while app.pending_transcript_copy.is_some() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        let copied = take_test_clipboard_text().unwrap();
        assert!(copied.starts_with("![Image](file:///"), "{copied}");
        let chat = app.focused_chat().unwrap();
        let id = chat.session_id;
        let log = fs::read_to_string(&chat.markdown_log_path).unwrap();
        assert!(log.contains("forgra:image/") && !log.contains(&data) && !log.contains("file:///"));
        drop(app);

        let mut app = test_app(root.clone());
        app.runtime_tx = Some(tx.clone());
        app.interactive_sessions = load_interactive_sessions(&root).unwrap();
        app.open_interactive_session_card(id);
        loop {
            let message = receive_tui_message(&mut rx).await;
            let ready = matches!(message, TuiMessage::ChatHistory(..));
            app.handle_tui_message_with_sender(message, &tx);
            if ready {
                break;
            }
        }
        expect_model_image(&mut app, &tx, &mut rx).await;
        let (tab, reply) = app.current_reply().unwrap();
        assert_eq!(reply.text, written);
        let request = reply.request;
        app.copy_reply(tab, request, &tx);
        while app.pending_transcript_copy.is_some() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        assert_eq!(take_test_clipboard_text().as_deref(), Some(copied.as_str()));
        let path = url::Url::parse(
            copied
                .strip_prefix("![Image](")
                .unwrap()
                .strip_suffix(')')
                .unwrap(),
        )
        .unwrap()
        .to_file_path()
        .unwrap();
        fs::remove_file(path).unwrap();
        app.copy_reply(tab, request, &tx);
        while app.pending_transcript_copy.is_some() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        assert_eq!(
            take_test_clipboard_text().as_deref(),
            Some("Image unavailable")
        );
        app.focus_pane = FocusPane::Composer;
        app.composer.set_prompt("what next".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        while app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        let requests = fs::read_to_string(root.join("requests.jsonl")).unwrap();
        let next = requests
            .lines()
            .find(|s| s.contains("what next"))
            .unwrap_or_else(|| panic!("{harness:?} {:?} {requests}", app.error_message));
        assert!(
            !next.contains("forgra:image/") && !next.contains(&data) && !next.contains("file:///")
        );
    }
}

#[tokio::test]
async fn model_images_buffered_acp_text_and_reopened_select_all() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (owner, store) = crate::tui::image_history::tests::session();
    let root = Utf8Path::from_path(owner.path()).unwrap().to_owned();
    let record = load_interactive_sessions(&root).unwrap().remove(0);
    let before = "Béfore:";
    let content = json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(fixture())});
    let event = crate::tui::image_history::DirectImages::default()
        .acp(&store, "OpenCode", &content, before.len())
        .unwrap();
    let events = vec![event, TranscriptEvent::agent(format!("{before}after"))];
    let path = root.join("transcript.md");
    fs::write(
        &path,
        events.iter().map(encoded_transcript).collect::<String>(),
    )
    .unwrap();
    for reopened in [false, true] {
        let mut app = test_app(root.clone());
        clear_startup_tab(&mut app);
        let mut session = codex_session_stub("images");
        session.session_id = record.id;
        session.state_dir = root.clone();
        session.markdown_log_path = path.clone();
        if reopened {
            let history =
                crate::tui::tasks::indexed_history(&path, &Default::default(), false, None)
                    .unwrap()
                    .unwrap();
            session.history = Some((fs::metadata(&path).unwrap().len(), history));
        } else {
            session.semantic_transcript = events.clone();
        }
        app.interactive_sessions = vec![record.clone()];
        let tab = push_chat_fold_session(&mut app, session);
        let (tx, mut rx) = mpsc::unbounded_channel();
        expect_model_image(&mut app, &tx, &mut rx).await;
        let buffer = render_to_buffer(&mut app, 120, 46);
        let row = |text| text_position(&buffer, text).unwrap().1;
        assert!(row(before) < row("[image]") && row("▀") < row("after"));
        app.handle_codex_session_tab_key(ctrl_key('a'));
        app.copy_codex_session_transcript_selection(tab);
        assert_eq!(app.pending_transcript_copy.is_some(), reopened);
        while app.pending_transcript_copy.is_some() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        assert_eq!(
            take_test_clipboard_text().as_deref(),
            Some("Béfore:\n[image]\nafter")
        );
    }
}

#[tokio::test]
async fn image_history_dashboard_json_renders_only_model_prose() {
    let (_temp, root) = temp_root();
    let step = crate::workflows::AUDIT_CODEBASE_PROMPT_STEP_ID;
    let (run, path) = single_artifact_recent_task(&root, step, "output.json", "{}");
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let execution = &run.metadata.step_executions[0];
    let images = ImageStore::execution(&store, step, execution.sequence).unwrap();
    let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, fixture());
    let mut value = json!({
        "improved_prompt": format!("Check this\n\n![plot](data:image/png;base64,{encoded})"),
        "rationale": "Keep `![example](example.png)` literal"
    });
    images.prose(&mut value, &mut vec![]);
    assert!(value.to_string().contains("forgra:image/"));
    fs::write(path, value.to_string()).unwrap();
    let mut app = test_app(root);
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        step,
        Some(execution),
        None,
    ));
    let (tx, mut rx) = mpsc::unbounded_channel();
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        render_to_buffer(&mut app, 120, 46);
    }
    expect_model_image(&mut app, &tx, &mut rx).await;
    let _guard = crate::tui::guarded_fs::forbid_io();
    let text = buffer_to_text(&render_to_buffer(&mut app, 120, 46));
    assert!(
        text.contains("Check this") && text.contains("![example](example.png)"),
        "{text}"
    );
    assert!(!text.contains("forgra:image/"), "{text}");
}

#[tokio::test]
async fn model_images_short_historical_result_fits_and_prepares() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("photo.png"), fixture()).unwrap();
    let (task, dir) = write_completed_ask_task(&root, "ask", "Original", "![photo](photo.png)");
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let task_key = seed_active_task_for_finished_task(&mut app, task, dir.clone());
    finish_task_ok(&mut app, task_key, task, dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    expect_model_image(&mut app, &tx, &mut rx).await;
    let buffer = render_to_buffer(&mut app, 120, 46);
    let (x, y) = text_position(&buffer, "[current file]").unwrap();
    assert!(matches!(
        app.images.hit(x, y, true),
        Some((_, crate::tui::model_images::Action::Open(_, Some(_))))
    ));
}

#[tokio::test]
async fn model_images_ask_answer_with_only_a_download_link() {
    use crate::tui::image_history::DirectImages;
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (_temp, root) = temp_root();
    let (task, dir) = write_completed_ask_task(&root, "ask", "Original", "[download](photo.png)");
    let store = ArtifactStore::open(&root, task).unwrap();
    let images = ImageStore::execution(&store, "ask", 1).unwrap();
    let content = json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(fixture())});
    let event = DirectImages::default()
        .acp(&images, "OpenCode", &content, 0)
        .unwrap();
    fs::write(dir.join("01-ask/transcript.md"), encoded_transcript(&event)).unwrap();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let task_key = seed_active_task_for_finished_task(&mut app, task, dir.clone());
    finish_task_ok(&mut app, task_key, task, dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    expect_model_image(&mut app, &tx, &mut rx).await;
    assert_eq!(
        app.layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .max_scroll,
        0
    );
    drop(app);
    let mut app = test_app(root);
    app.runtime_tx = Some(tx.clone());
    app.continue_ask(task);
    loop {
        let message = receive_tui_message(&mut rx).await;
        let ready = matches!(message, TuiMessage::ChatHistory(..));
        app.handle_tui_message_with_sender(message, &tx);
        if ready {
            break;
        }
    }
    expect_model_image(&mut app, &tx, &mut rx).await;
    let buffer = render_to_buffer(&mut app, 120, 46);
    assert!(text_position(&buffer, "download").unwrap().1 < text_position(&buffer, "▀").unwrap().1);
}

#[test]
fn image_history_ask_copy_enriches_only_verified_execution_output() {
    use crate::tui::image_history::DirectImages;
    use base64::{Engine, engine::general_purpose::STANDARD};
    for mixed in [false, true] {
        let (_temp, root) = temp_root();
        let (task, dir) = write_completed_ask_task(&root, "ask", "Original", "answer");
        let store = ArtifactStore::open(&root, task).unwrap();
        let images = ImageStore::execution(&store, "ask", 1).unwrap();
        let mut direct = DirectImages::default();
        let content =
            json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(fixture())});
        let event = direct.acp(&images, "OpenCode", &content, 0).unwrap();
        // A capture without a transcript receipt must not leak onto the clipboard.
        let _ = direct.acp(
            &images,
            "OpenCode",
            &json!({"type":"image","data":"bad"}),
            0,
        );
        let answer = if mixed {
            "Written [reply](https://example.test)".into()
        } else {
            format!("![Image](forgra:image/{})", event.item_id().unwrap())
        };
        fs::write(dir.join("01-ask/output.md"), &answer).unwrap();
        fs::write(dir.join("01-ask/transcript.md"), encoded_transcript(&event)).unwrap();
        let mut app = test_app(root);
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.runtime_tx = Some(tx.clone());
        app.continue_ask(task);
        loop {
            let message = rx.blocking_recv().unwrap();
            let ready = matches!(message, TuiMessage::ChatHistory(..));
            app.handle_tui_message(message);
            if ready {
                break;
            }
        }
        let (tab, reply) = app.current_reply().unwrap();
        assert_eq!(reply.text.as_ref(), answer);
        app.copy_reply(tab, reply.request, &tx);
        while app.pending_transcript_copy.is_some() {
            app.handle_tui_message(rx.blocking_recv().unwrap());
        }
        let copied = take_test_clipboard_text().unwrap();
        assert!(
            copied.contains("file:///") && !copied.contains("Image unavailable"),
            "{copied}"
        );
        if mixed {
            assert!(copied.starts_with(&format!("{answer}\n\n")));
        }
        assert_eq!(
            fs::read_to_string(dir.join("01-ask/output.md")).unwrap(),
            answer
        );
    }
}

#[test]
fn model_images_settings_are_portable() {
    use crate::tui::config::ModelImages;
    let (_temp, root) = temp_git_root();
    let (_home, home) = temp_root();
    let (mut app, _, _) = test_app_with_channels(root.clone());
    assert_eq!(app.images.mode, ModelImages::Auto);
    app.open_core_tab(MainView::Settings);
    app.settings.selection = SettingsSelection::Action(SettingsAction::ModelImages);
    for mode in [ModelImages::Blocks, ModelImages::Labels, ModelImages::Auto] {
        app.handle_settings_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.images.mode, mode);
        assert_eq!(load_tui_config(&root).0.model_images, mode);
        assert!(buffer_to_text(&render_to_buffer(&mut app, 170, 52)).contains("Model images"));
        let snapshot = home.join("defaults.json");
        crate::runtime_config::defaults::save(&root, snapshot.as_std_path(), true).unwrap();
        let config: serde_json::Value = crate::artifacts::read_json(&snapshot).unwrap();
        assert_eq!(
            config["tui"]["model_images"],
            serde_json::to_value(mode).unwrap()
        );
    }
}

#[tokio::test]
async fn model_images_disk_free_live_resize_and_invalidate() {
    use crate::tui::config::{IconMode, ModelImages};
    let (owner, store) = crate::tui::image_history::tests::session();
    let root = Utf8Path::from_path(owner.path()).unwrap().to_owned();
    let record = load_interactive_sessions(&root).unwrap().remove(0);
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, fixture());
    let capture = store.markdown(
        "m".into(),
        &format!("Before ![diagram](data:image/png;base64,{data}) after\n\nFollowing"),
    );
    let mut events = vec![TranscriptEvent::agent(capture.text.clone())];
    events.extend(capture.events);
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.icon_mode = IconMode::Unicode;
    app.images.mode = ModelImages::Blocks;
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Preview");
    session.session_id = record.id;
    session.semantic_transcript = events;
    session.semantic_transcript_version = 1;
    let tab = push_chat_fold_session(&mut app, session);
    let (logs, _) = mpsc::unbounded_channel();
    app.focus_pane = FocusPane::Composer;
    let draw = |app: &mut TuiApp, width| {
        let _guard = crate::tui::guarded_fs::forbid_io();
        app.handle_key(
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert_eq!(app.composer.prompt, "t");
        app.handle_composer_paste_text("yping");
        #[cfg(windows)]
        crate::tui::runtime::prepare_commit_completion(app, &mut WindowsVtInputConverter::new());
        let buf = render_to_buffer(app, width, 36);
        app.composer.clear_prompt();
        buf
    };
    for width in [110, 64, 110] {
        let mut buf = draw(&mut app, width);
        for _ in 0..2 {
            if text_position(&buf, "▀").is_some() {
                break;
            }
            loop {
                let msg = receive_tui_message(&mut rx).await;
                let ready = matches!(msg, TuiMessage::ModelImage(_));
                app.handle_tui_message_with_sender(msg, &tx);
                if ready {
                    break;
                }
            }
            buf = draw(&mut app, width);
        }
        let text = buffer_to_text(&buf);
        assert!(text.contains("▀"), "{text}");
        assert!(buffer_to_text(&draw(&mut app, width)).contains('▀'));
        let body = &codex_session_tab_ref(&app, tab)
            .render_cache
            .as_ref()
            .unwrap()
            .body;
        let (anchor, focus) = body.select_all_positions().unwrap();
        assert_eq!(
            body.selected_text(crate::tui::selectable_text::SelectableTextRange { anchor, focus })
                .unwrap(),
            capture.text
        );
        let (x, y) = text_position(&buf, "▀").unwrap();
        let (opened, requests) = std::sync::mpsc::channel();
        assert!(app.activate_document_link_with(x, y, move |request| {
            let crate::tui::markdown::navigation::Request::Registered(path) = request else {
                panic!("Expected saved original")
            };
            opened.send(path.clone()).unwrap();
            Ok(())
        }));
        let path = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(fs::read(path).unwrap(), fixture());
        if width == 64 {
            let session = app.codex_session_tab_mut_by_id(tab).unwrap();
            let events = std::mem::take(&mut session.semantic_transcript);
            session.history = Some((
                events.len() as u64,
                crate::tui::tasks::SemanticTranscriptSource::from_replay(events),
            ));
            session.semantic_transcript_version += 1;
        }
        app.images.invalidate();
    }
}

#[tokio::test]
async fn model_images_deleted_current_file_invalidates_prepared_preview() {
    let (owner, _store) = crate::tui::image_history::tests::session();
    let root = Utf8Path::from_path(owner.path()).unwrap().to_owned();
    let record = load_interactive_sessions(&root).unwrap().remove(0);
    let path = root.join("current.png");
    fs::write(&path, fixture()).unwrap();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut session = codex_session_stub("Old reply");
    session.session_id = record.id;
    session.semantic_transcript = vec![TranscriptEvent::agent("Here ![chart](current.png)")];
    session.semantic_transcript_version = 1;
    session.status = CodexSessionStatus::Idle;
    push_chat_fold_session(&mut app, session);
    expect_model_image(&mut app, &tx, &mut rx).await;
    let buf = render_to_buffer(&mut app, 120, 46);
    let (x, y) = text_position(&buf, "▀").unwrap();
    fs::remove_file(&path).unwrap();
    assert!(app.activate_document_link_with(x, y, |_| panic!("deleted image opened")));
    loop {
        let msg = receive_tui_message(&mut rx).await;
        let changed = matches!(msg, TuiMessage::CurrentImageChanged(Some(_)));
        app.handle_tui_message_with_sender(msg, &tx);
        if changed {
            break;
        }
    }
    let buffer = loop {
        let buffer = {
            let _guard = crate::tui::guarded_fs::forbid_io();
            render_to_buffer(&mut app, 120, 46)
        };
        assert!(text_position(&buffer, "▀").is_none());
        if text_position(&buffer, "[image unavailable:").is_some() {
            break buffer;
        }
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    };
    fs::write(&path, fixture()).unwrap();
    let (viewer, requests) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer);
    click_image(&mut app, text_position(&buffer, "chart").unwrap(), false);
    assert_eq!(
        requests.recv_timeout(Duration::from_secs(3)).unwrap(),
        crate::tui::markdown::navigation::Request::Registered(path)
    );
    expect_model_image(&mut app, &tx, &mut rx).await;
}

fn click_image(app: &mut TuiApp, (x, y): (u16, u16), ctrl: bool) {
    let mut press = mouse(MouseEventKind::Down(MouseButton::Left), x, y);
    if ctrl {
        press.modifiers = KeyModifiers::CONTROL;
    }
    app.handle_mouse_event(press);
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x, y));
}

#[tokio::test]
async fn model_images_screenshot_links_live_and_saved() {
    use crate::tui::config::{IconMode, ModelImages};
    use crate::tui::markdown::navigation::Request;
    let (owner, _) = crate::tui::image_history::tests::session();
    let root = Utf8Path::from_path(owner.path()).unwrap().to_owned();
    let record = load_interactive_sessions(&root).unwrap().remove(0);
    let (_pictures, folder) = temp_root();
    let first = folder.join("Forgra-interactive-open.png");
    let second = folder.join("Forgra-interactive-session.png");
    for path in [&first, &second] {
        fs::write(path, fixture()).unwrap();
    }
    let markdown = format!(
        "Saved two PNGs in your Pictures folder.\n\n- [Newly opened interactive session]({})\n- [Active interactive session]({})",
        first.as_str().replace('\\', "/"),
        second.as_str().replace('\\', "/")
    );
    let events: Vec<_> = markdown
        .as_bytes()
        .chunks(11)
        .map(|chunk| {
            TranscriptEvent::tool_output(
                Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
                None,
                std::str::from_utf8(chunk).unwrap(),
            )
            .with_item_id(Some("reply".into()))
            .with_status(Some("0".into()))
        })
        .collect();
    let transcript = root.join("reply.md");
    let raw = events.iter().map(encoded_transcript).collect::<String>();
    fs::write(&transcript, &raw).unwrap();
    for (mode, replay, width) in [
        (ModelImages::Auto, false, 120),
        (ModelImages::Blocks, true, 64),
        (ModelImages::Labels, true, 120),
    ] {
        let mut app = test_app(root.clone());
        clear_startup_tab(&mut app);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        app.runtime_tx = Some(tx.clone());
        let (viewer, requests) = std::sync::mpsc::channel();
        app.images.test_viewer = Some(viewer);
        app.icon_mode = IconMode::Unicode;
        app.images.mode = mode;
        let mut session = codex_session_stub("Screenshots");
        session.session_id = record.id;
        session.cwd = root.clone();
        session.state_dir = root.clone();
        session.markdown_log_path = transcript.clone();
        session.semantic_transcript_version = 1;
        if replay {
            session.status = CodexSessionStatus::Idle;
            session.active_turn_generation = None;
            session.history = Some((
                raw.len() as u64,
                crate::tui::tasks::indexed_history(&transcript, &Default::default(), false, None)
                    .unwrap()
                    .unwrap(),
            ));
        } else {
            for event in events.iter().cloned() {
                crate::tui::codex_session::append_codex_session_semantic_event(&mut session, event);
            }
        }
        let tab = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
        app.activate_tab_by_id(tab);
        app.focus_pane = FocusPane::Composer;
        let draw = |app: &mut TuiApp, width| {
            let _guard = crate::tui::guarded_fs::forbid_io();
            app.handle_key(
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            app.handle_composer_paste_text("yping");
            let buf = render_to_buffer(app, width, 46);
            app.composer.clear_prompt();
            buf
        };
        let mut buf = draw(&mut app, width);
        let expected = if mode == ModelImages::Labels { 0 } else { 2 };
        for _ in 0..6 {
            let text = buffer_to_text(&buf);
            if text.matches('▀').count() == expected && text.matches("[current file]").count() == 2
            {
                break;
            }
            let msg = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap_or_else(|_| panic!("Missing previews {mode:?}\n{text}"))
                .unwrap();
            app.handle_tui_message_with_sender(msg, &tx);
            buf = draw(&mut app, width);
        }
        let buf = draw(&mut app, width);
        let text = buffer_to_text(&buf);
        let pos = |s| text_position(&buf, s).unwrap_or_else(|| panic!("{s} missing in {text}"));
        let a = pos("Newly");
        let b = pos("Active");
        let label = pos("[current file]");
        assert!(a.1 < label.1 && label.1 < b.1, "{text}");
        assert_eq!(text.matches('▀').count(), expected, "{text}");
        let body = &codex_session_tab_ref(&app, tab)
            .render_cache
            .as_ref()
            .unwrap()
            .body;
        let (anchor, focus) = body.select_all_positions().unwrap();
        assert_eq!(
            body.selected_text(crate::tui::selectable_text::SelectableTextRange { anchor, focus })
                .as_deref(),
            Some(markdown.as_str())
        );
        let opened = |file: &Utf8Path| {
            assert_eq!(
                requests.recv_timeout(Duration::from_secs(5)).unwrap(),
                Request::Registered(file.to_owned())
            )
        };
        let down = mouse(MouseEventKind::Down(MouseButton::Left), a.0, a.1);
        let up = mouse(MouseEventKind::Up(MouseButton::Left), a.0, a.1);
        app.handle_mouse_event(down);
        assert!(requests.try_recv().is_err());
        render_to_buffer(&mut app, width, 46);
        app.handle_mouse_event(up);
        opened(&first);
        click_image(&mut app, b, true);
        opened(&second);
        click_image(&mut app, label, false);
        opened(&first);
        if expected > 0 {
            let preview = pos("▀");
            assert!(preview.1 < b.1);
            click_image(&mut app, preview, true);
            opened(&first);
            let last = text
                .lines()
                .enumerate()
                .filter_map(|(i, line)| line.contains('▀').then_some(i))
                .last()
                .unwrap() as u16;
            assert!(last > b.1);
            click_image(&mut app, (preview.0, last), false);
            opened(&second);
        }
        if width == 120 {
            click_image(&mut app, pos("Forgra-interactive-session.png"), false);
            opened(&second);
        }
        app.handle_mouse_event(down);
        app.tree.open = true;
        app.handle_mouse_event(up);
        click_image(&mut app, a, true);
        app.tree.open = false;
        app.handle_mouse_event(up);
        app.handle_mouse_event(down);
        app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, a.0, a.1));
        app.handle_mouse_event(up);
        assert!(requests.recv_timeout(Duration::from_millis(100)).is_err());
        app.handle_mouse_event(down);
        app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), b.0, b.1));
        app.handle_mouse_event(up);
        assert!(
            app.codex_session_transcript_selection
                .as_ref()
                .unwrap()
                .has_selection()
        );
        app.handle_mouse_event(down);
        render_to_buffer(&mut app, width - 8, 46);
        app.handle_mouse_event(up);
        assert!(requests.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(fs::read_to_string(&transcript).unwrap(), raw);
    }
}

#[tokio::test]
async fn model_images_external_ask_change_requires_second_click() {
    use crate::tui::markdown::navigation::Request;
    let (_temp, root) = temp_git_root();
    let (_other, dir) = temp_root();
    let path = dir.join("external photo.png");
    image::DynamicImage::new_rgb8(960, 720).save(&path).unwrap();
    let answer = format!(
        "See [photo]({}) here.",
        url::Url::from_file_path(&path).unwrap()
    );
    let (task, dir) = write_completed_ask_task(&root, "ask", "Original", &answer);
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (viewer, requests) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer);
    let key = seed_active_task_for_finished_task(&mut app, task, dir.clone());
    finish_task_ok(&mut app, key, task, dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    expect_model_image(&mut app, &tx, &mut rx).await;
    let buffer = render_to_buffer(&mut app, 120, 46);
    let preview = text_position(&buffer, "▀").unwrap();
    let text = buffer_to_text(&buffer);
    assert!(
        text.lines().filter(|line| line.contains('▀')).count() >= 6,
        "{text}"
    );
    let mut replacement = fixture();
    replacement.push(0);
    fs::write(&path, replacement).unwrap();
    click_image(&mut app, preview, false);
    loop {
        let msg = receive_tui_message(&mut rx).await;
        let changed = matches!(msg, TuiMessage::CurrentImageChanged(None));
        app.handle_tui_message_with_sender(msg, &tx);
        if changed {
            break;
        }
    }
    assert!(requests.try_recv().is_err());
    assert!(app.status_message.as_ref().unwrap().contains("Click again"));
    expect_model_image(&mut app, &tx, &mut rx).await;
    let buffer = render_to_buffer(&mut app, 120, 46);
    click_image(&mut app, text_position(&buffer, "photo").unwrap(), true);
    assert_eq!(
        requests.recv_timeout(Duration::from_secs(5)).unwrap(),
        Request::Registered(path)
    );
}

#[tokio::test]
async fn model_images_workflow_artifact_only_reads_complete_prose() {
    let (_temp, root) = temp_git_root();
    let (_pictures, dir) = temp_root();
    let path = dir.join("workflow.png");
    fs::write(&path, fixture()).unwrap();
    let url = url::Url::from_file_path(&path).unwrap();
    let output = json!({
        "summary": format!("See [picture]({url}) in the report."),
        "changed_files": [format!("[file]({url})")],
        "validation_summary": "Example: `[literal](example.png)`"
    });
    let text = serde_json::to_string_pretty(&output).unwrap();
    let (run, artifact) = single_artifact_recent_task(&root, "implement", "output.json", &text);
    let task = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (viewer, requests) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer);
    let _guard = crate::tui::guarded_fs::forbid_io();
    expect_model_image(&mut app, &tx, &mut rx).await;
    let buf = render_to_buffer(&mut app, 120, 46);
    let rendered = buffer_to_text(&buf);
    assert_eq!(rendered.matches("[current file]").count(), 1, "{rendered}");
    assert!(rendered.contains("[literal]"), "{rendered}");
    let position = text_position(&buf, "picture").unwrap();
    assert!(position.1 < text_position(&buf, "▀").unwrap().1);
    click_image(&mut app, position, false);
    assert_eq!(
        requests.recv_timeout(Duration::from_secs(5)).unwrap(),
        crate::tui::markdown::navigation::Request::Registered(path)
    );
    drop(_guard);
    assert_eq!(fs::read_to_string(artifact).unwrap(), text);
}

#[test]
fn model_images_truncated_output_is_plain_text() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "implement",
        "output.json",
        "{\n  \"summary\": \"See [picture](chart.png)\",\n",
    );
    let task = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task);
    let rendered = render_to_text(&mut app, 130, 40);
    assert!(rendered.contains("[picture](chart.png)"), "{rendered}");
}

#[tokio::test]
async fn model_images_workflow_prose_links_show_and_report_viewer_errors() {
    let (_temp, root) = temp_git_root();
    let (_pictures, dir) = temp_root();
    let path = dir.join("workflow.png");
    fs::write(&path, fixture()).unwrap();
    let url = url::Url::from_file_path(&path).unwrap();
    let step = crate::workflows::AUDIT_CODEBASE_PROMPT_STEP_ID;
    let body = json!({
        "improved_prompt":format!("Check [result]({url}) before continuing."),
        "rationale": "This is \x60[code](ignored.png)\x60"
    });
    let (run, _) = single_artifact_recent_task(&root, step, "output.json", &body.to_string());
    let mut app = test_app(root);
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        step,
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    let (tx, mut rx) = mpsc::unbounded_channel();
    expect_model_image(&mut app, &tx, &mut rx).await;
    let buffer = render_to_buffer(&mut app, 120, 46);
    let (x, y) = text_position(&buffer, "workflow.png").unwrap();
    assert!(y < text_position(&buffer, "▀").unwrap().1);
    assert_eq!(buffer_to_text(&buffer).matches("[current file]").count(), 1);
    assert!(app.activate_document_link_with(x, y, move |request| {
        assert_eq!(
            request,
            &crate::tui::markdown::navigation::Request::Registered(path.clone())
        );
        anyhow::bail!("No viewer")
    }));
    loop {
        let msg = receive_tui_message(&mut rx).await;
        let error = matches!(msg, TuiMessage::LinkError(_));
        app.handle_tui_message_with_sender(msg, &tx);
        if error {
            break;
        }
    }
    assert!(app.error_message.unwrap().contains("No viewer"));
}
