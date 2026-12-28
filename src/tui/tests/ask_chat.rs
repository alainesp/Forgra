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
