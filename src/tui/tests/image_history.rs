use super::*;
use crate::tui::image_history::ImageStore;

fn fixture() -> Vec<u8> {
    let mut output = io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(5, 5)
        .write_to(&mut output, image::ImageFormat::Png)
        .unwrap();
    output.into_inner()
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
