use super::*;
use std::fs;

#[test]
fn claude_replays_partial_transcripts_and_reconciles_result_totals() {
    let root = tempfile::tempdir().unwrap();
    let env = ProjectCommandEnvironment::for_test_variable("CLAUDE_CONFIG_DIR", root.path().into());
    let mut capture = UsageCapture::new(HarnessKind::Claude, &env, None).unwrap();
    let session = capture.launch_id.clone();
    let dir = root.path().join("projects/project");
    fs::create_dir_all(&dir).unwrap();
    let mut source = File::create(dir.join(format!("{session}.jsonl"))).unwrap();
    let mut ledger = UsageLedger::default();
    let message = |s: &str, id: &str, model: &str| json!({"type":"assistant","sessionId":s,"message":{"id":id,"model":model,"usage":{"input_tokens":10,"cache_read_input_tokens":2,"cache_creation":{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":4},"output_tokens":3}}});
    writeln!(source, "{}", message("other", "X", "wrong")).unwrap();
    let mut row = message(&session, "one", "claude-sonnet-5-5");
    row["message"]["content"] = json!("x".repeat(5 * 1024 * 1024));
    writeln!(source, "{row}").unwrap();
    writeln!(source, "{row}").unwrap();
    write!(source, "{}", message(&session, "two", "claude-opus-5-5")).unwrap();
    capture.poll(&mut ledger, true);
    assert_eq!(ledger.snapshot().0.tokens_read, 17);
    writeln!(source).unwrap();
    capture.poll(&mut ledger, true);
    let (totals, requests) = ledger.snapshot();
    assert_eq!((totals.tokens_read, totals.tokens_cache_written), (34, 10));
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].cache_write_1h_tokens, Some(4));
    let mut result = json!({"type":"result","session_id":session,"modelUsage":{"claude-sonnet-5-5":{"inputTokens":20,"outputTokens":6,"cacheReadInputTokens":4,"cacheCreationInputTokens":10}}});
    result["modelUsage"]["claude-opus-5-5"] = json!({"inputTokens":10,"outputTokens":3,"cacheReadInputTokens":2,"cacheCreationInputTokens":5});
    for _ in 0..2 {
        assert!(capture.claude_result(&result, &mut ledger));
    }
    assert_eq!(ledger.snapshot().0.tokens_read, 51);
    let aliased = result["modelUsage"]
        .as_object_mut()
        .unwrap()
        .remove("claude-opus-5-5")
        .unwrap();
    result["modelUsage"]["claude-opus-5-5[1m]"] = aliased;
    assert!(capture.claude_result(&result, &mut ledger));
    assert_eq!(ledger.snapshot().0.tokens_read, 51);
    assert!(ledger.snapshot().1.iter().all(|r| r.model.is_some()));
    let opus = result["modelUsage"]
        .as_object_mut()
        .unwrap()
        .remove("claude-opus-5-5[1m]")
        .unwrap();
    result["modelUsage"]["different-deployment"] = opus;
    assert!(capture.claude_result(&result, &mut ledger));
    assert!(
        ledger
            .snapshot()
            .1
            .iter()
            .any(|r| r.model.is_none() && r.input_tokens == 17)
    );
    result["session_id"] = json!("other");
    assert!(!capture.claude_result(&result, &mut ledger));
    assert_eq!(ledger.snapshot().1.len(), 3);

    // The provider totals arrived before the last message was flushed on interruption.
    writeln!(
        source,
        "{}",
        message(&session, "three", "claude-sonnet-5-5")
    )
    .unwrap();
    capture.poll(&mut ledger, true);
    let (total, records) = ledger.snapshot();
    assert_eq!((total.tokens_read, total.tokens_written), (51, 9));
    assert_eq!(records.len(), 3);
    assert!(records.iter().all(|r| r.model.is_some()));
}

#[test]
fn claude_result_before_transcript_retains_only_unrepresented_cache_writes() {
    let root = tempfile::tempdir().unwrap();
    let env = ProjectCommandEnvironment::for_test_variable("CLAUDE_CONFIG_DIR", root.path().into());
    let mut capture = UsageCapture::new(HarnessKind::Claude, &env, None).unwrap();
    let id = capture.launch_id.clone();
    let mut ledger = UsageLedger::default();
    let totals = json!({"type":"result", "session_id":id,
        "modelUsage":{"claude-opus-4-6[1m]":{"inputTokens":20,"outputTokens":6,"cacheReadInputTokens":4,"cacheCreationInputTokens":10}},
        "usage":{"service_tier":"standard", "cache_creation":{"ephemeral_5m_input_tokens":2,"ephemeral_1h_input_tokens":8}}});
    assert!(capture.claude_result(&totals, &mut ledger));
    let (original, records) = ledger.snapshot();
    assert_eq!(records[0].model.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(records[0].cache_write_1h_tokens, Some(8));
    let dir = root.path().join("projects/fixture");
    fs::create_dir_all(&dir).unwrap();
    let report = |message_id| {
        json!({"type":"assistant","sessionId":id,
        "message":{"id":message_id,"model":"claude-opus-4-6","usage":{"input_tokens":10,"output_tokens":3,
        "cache_read_input_tokens":2,"cache_creation_input_tokens":5,"cache_creation":{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":4}}}})
    };
    let mut file = File::create(dir.join(format!("{id}.jsonl"))).unwrap();
    writeln!(file, "{}", report("first")).unwrap();
    capture.poll(&mut ledger, true);
    let (partial, records) = ledger.snapshot();
    assert_eq!(partial, original);
    let remaining = records
        .iter()
        .find(|r| r.turn_id.as_deref() == Some("summary:claude-opus-4-6"))
        .unwrap();
    assert_eq!(
        (
            remaining.cache_write_5m_tokens,
            remaining.cache_write_1h_tokens
        ),
        (Some(1), Some(4))
    );
    for message_id in ["second", "first", "second"] {
        writeln!(file, "{}", report(message_id)).unwrap();
    }
    capture.poll(&mut ledger, true);
    assert!(capture.claude_result(&totals, &mut ledger));
    let (final_usage, records) = ledger.snapshot();
    assert_eq!(final_usage, original);
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|r| r.is_complete()));
}

#[test]
fn opencode_session_replay_keeps_step_identity_and_reconciles_cumulative_usage() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("opencode.db");
    let env = ProjectCommandEnvironment::for_test_variable("OPENCODE_DB", path.clone().into());
    let mut capture = UsageCapture::new(HarnessKind::OpenCode, &env, None).unwrap();
    let mut ledger = UsageLedger::default();
    let db = Connection::open(path).unwrap();
    db.execute_batch("CREATE TABLE session(id TEXT,parent_id TEXT,title TEXT,tokens_input INTEGER,tokens_output INTEGER,tokens_reasoning INTEGER,tokens_cache_read INTEGER,tokens_cache_write INTEGER);
        CREATE TABLE event(seq INTEGER,aggregate_id TEXT,type TEXT,data TEXT);").unwrap();
    db.execute(
        "INSERT INTO session VALUES ('bound',NULL,?1,30,6,2,4,0)",
        [format!("Forgra {}", capture.launch_id)],
    )
    .unwrap();
    let insert = |seq: i64, session: &str, kind: &str, data: Value| {
        db.execute(
            "INSERT INTO event VALUES (?1,?2,?3,?4)",
            rusqlite::params![seq, session, kind, data.to_string()],
        )
        .unwrap();
    };
    let start =
        json!({"assistantMessageID":"req","model":{"id":"gpt-5.6-sol","providerID":"opencode"}});
    let end = json!({"assistantMessageID":"req","tokens":{"input":10,"output":3,"reasoning":1,"cache":{"read":2,"write":0}}});
    insert(1, "bound", "session.step.started.1", start);
    insert(2, "bound", "session.step.ended.1", end.clone());
    insert(3, "bound", "session.step.ended.1", end.clone());
    insert(4, "other", "session.step.ended.1", end);
    capture.poll(&mut ledger, true);
    let (usage, records) = ledger.snapshot();
    assert_eq!((usage.tokens_read, usage.tokens_written), (34, 8));
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .any(|r| r.model.is_none() && r.input_tokens == 22)
    );
    insert(
        5,
        "bound",
        "message.updated.1",
        json!({"info":{"id":"req2","role":"assistant","modelID":"gemini-4-carbon","providerID":"google","tokens":{"input":20,"output":3,"reasoning":1,"cache":{"read":2,"write":0}}}}),
    );
    capture.poll(&mut ledger, true);
    assert_eq!(usage, ledger.snapshot().0);
    assert!(ledger.snapshot().1.iter().all(|r| r.model.is_some()));
    assert!(ledger.take_changed());
    capture.poll(&mut ledger, true);
    assert!(!ledger.take_changed());
}

#[test]
fn antigravity_session_callback_filters_metadata_and_deduplicates_redraws() {
    let root = tempfile::tempdir().unwrap();
    let mut capture = UsageCapture::new(
        HarnessKind::Antigravity,
        &Default::default(),
        Some(root.path()),
    )
    .unwrap();
    assert_eq!(capture.args[0], "--settings");
    let mut file = OpenOptions::new()
        .append(true)
        .open(&capture.env[0].1)
        .unwrap();
    let mut ledger = UsageLedger::default();
    let mut event = json!({"conversation_id":"chat","user":"private@example.com","model":{"id":"gemini-4-carbon"},"context_window":{
        "total_input_tokens":1000,"total_output_tokens":10,"current_usage":{"input_tokens":1000,"output_tokens":10,"cache_read_input_tokens":100}}});
    write_antigravity_observation(&event, &mut file).unwrap();
    write_antigravity_observation(&event, &mut file).unwrap();
    event["conversation_id"] = json!("foreign");
    write_antigravity_observation(&event, &mut file).unwrap();
    event["conversation_id"] = json!("chat");
    event["model"]["id"] = json!("gemini-4-hydrogen");
    event["context_window"] = json!({"total_input_tokens":1500,"total_output_tokens":14,"current_usage":{"input_tokens":500,"output_tokens":4}});
    write_antigravity_observation(&event, &mut file).unwrap();
    capture.poll(&mut ledger, true);
    let (totals, requests) = ledger.snapshot();
    assert_eq!(
        (
            totals.tokens_read,
            totals.tokens_written,
            totals.tokens_cached
        ),
        (1500, 14, 100)
    );
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].model.as_deref(), Some("gemini-4-hydrogen"));
    assert!(
        requests[1]
            .incomplete_reasons
            .iter()
            .any(|r| r == "cached_input_tokens_missing")
    );
    event["context_window"] = json!({"total_input_tokens":1700,"total_output_tokens":40});
    write_antigravity_observation(&event, &mut file).unwrap();
    capture.poll(&mut ledger, true);
    assert_eq!(ledger.snapshot().0.tokens_read, 1700);
    assert!(ledger.snapshot().1.last().unwrap().model.is_none());
    event["context_window"]["current_usage"] = json!({"input_tokens":200,"output_tokens":26});
    write_antigravity_observation(&event, &mut file).unwrap();
    event["model"]["id"] = json!("gemini-4-neon");
    write_antigravity_observation(&event, &mut file).unwrap();
    capture.poll(&mut ledger, true);
    let (totals, requests) = ledger.snapshot();
    assert_eq!((totals.tokens_read, totals.tokens_written), (1700, 40));
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|r| r.model.is_some()));
    assert_eq!(requests[2].model.as_deref(), Some("gemini-4-hydrogen"));
    assert!(
        !fs::read_to_string(&capture.env[0].1)
            .unwrap()
            .contains("private")
    );
}
