use std::{
    sync::{Arc, Barrier, mpsc},
    thread,
    time::Duration,
};

use anyhow::bail;
use serde_json::{Value, json};

use crate::artifacts::paths::{ATTACHMENTS_DIR, FINAL_PATCH_FILE};
use crate::artifacts::persistence::set_before_persist_fault_hook;
use crate::test_support::{TestTempDir, temp_utf8_dir};
use crate::workflows::types::{GateResult, Step};

use super::*;

fn temp_store() -> (TestTempDir, ArtifactStore) {
    let (temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    (temp, store)
}

fn read_only_plan_step() -> Step {
    Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap()
}

#[test]
fn pending_task_root_is_lazy_and_failed_first_write_removes_empty_execution_parent() {
    let (_temp, store) = temp_store();
    let root_entries = fs::read_dir(store.root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(root_entries, ["task.json"]);
    assert!(!store.attachments_dir().exists());
    assert!(!store.root().join("history").exists());

    let execution_dir = store.root().join("01-plan");
    let _fault = set_before_persist_fault_hook(|path| {
        if path.ends_with("plan.md") {
            bail!("injected execution write failure");
        }
        Ok(())
    });
    let error = store.write_markdown_artifact("plan", "# Plan").unwrap_err();
    assert!(format!("{error:#}").contains("injected execution write failure"));
    assert!(!execution_dir.exists());

    fs::create_dir_all(&execution_dir).unwrap();
    fs::write(execution_dir.join("sentinel.txt"), "keep").unwrap();
    let error = store.write_markdown_artifact("plan", "# Plan").unwrap_err();
    assert!(format!("{error:#}").contains("injected execution write failure"));
    assert_eq!(
        fs::read_to_string(execution_dir.join("sentinel.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn artifact_store_treats_unmarked_task_directory_as_unknown_without_modifying_it() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("legacy", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut value = serde_json::to_value(&metadata).unwrap();
    value.as_object_mut().unwrap().remove("storage_layout");
    write_json(store.metadata_path(), &value).unwrap();

    let error = ArtifactStore::open(&root, metadata.id).unwrap_err();
    assert!(error.is::<UnsupportedRecord>());
    assert_eq!(read_json::<Value>(store.metadata_path()).unwrap(), value);
    assert!(!store.root().join(".corrupt").exists());
}

#[test]
fn unsupported_execution_timing_blocks_edits_without_changing_files() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let started_at = OffsetDateTime::now_utc();
    metadata.record_step_execution_start("tests", 1, started_at);
    metadata.record_step_execution_start("tests", 2, started_at);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let mut saved: Value = read_json(store.metadata_path()).unwrap();
    let batches = json!([{
        "slot_wait_ms": 42, "execution_ms": 108,
        "commands": [{"command": ["cargo", "test"], "started_at": started_at, "duration_ms": 96}]
    }]);
    saved["step_executions"][0]["test_batches"] = batches.clone();
    write_json(store.metadata_path(), &saved).unwrap();

    let original = fs::read(store.metadata_path()).unwrap();
    assert!(store.set_favorite(true).is_err());
    assert!(ArtifactStore::open(&target, metadata.id).is_err());
    assert_eq!(fs::read(store.metadata_path()).unwrap(), original);
}

#[test]
fn artifact_store_writes_metadata_and_artifacts() {
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    assert_eq!(store.root(), task_root(&target, metadata.id));
    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.id, metadata.id);

    let schema = read_only_plan_step().output_schema;

    store
        .write_artifact("plan", &json!({"passed":true,"summary":"ok"}), &schema)
        .unwrap();
    assert_eq!(
        store.read_artifact("plan").unwrap(),
        json!({"passed": true, "summary": "ok"})
    );
    assert_eq!(
        store
            .artifact_path_with_format("plan", StepArtifactFormat::Json)
            .file_name(),
        Some("output.json")
    );

    store
        .append_attempt_transcript_segment(
            "implement",
            1,
            TranscriptStreamKind::Stdout,
            "message\n",
        )
        .unwrap();
    store
        .append_attempt_transcript_segment(
            "implement",
            1,
            TranscriptStreamKind::Stderr,
            "diagnostic\n",
        )
        .unwrap();
    let transcript = fs::read_to_string(store.transcript_artifact_path("implement")).unwrap();
    assert_eq!(
        visible_transcript_text(&transcript),
        "message\ndiagnostic\n"
    );

    let markdown_rel = store.write_markdown_artifact("plan_md", "# Plan").unwrap();
    assert_eq!(markdown_rel, "03-plan-md/output.md");
    assert_eq!(store.read_markdown_artifact("plan_md").unwrap(), "# Plan");
    assert_eq!(
        store
            .artifact_path_with_format("plan_md", StepArtifactFormat::Markdown)
            .file_name(),
        Some("output.md")
    );
    assert!(
        store
            .artifact_path_with_format("plan_md", StepArtifactFormat::Markdown)
            .exists()
    );
}

#[test]
fn claude_invocation_history_requires_task_marker_and_rejects_nested_fake_provider() {
    let (_temp, store) = temp_store();
    store.acquire_execution_for_write("git", Some(1)).unwrap();
    let path = store.harness_invocations_path("git");
    let mut history = json!([{
        "step_id":"git", "invocation_index":1, "attempt":1,
        "mode":"read_only", "harness":"claude", "cwd":store.root(),
        "started_at":time::OffsetDateTime::UNIX_EPOCH, "status":"running"
    }]);
    let reject = |history: &Value| {
        write_json(&path, history).unwrap();
        let before = fs::read(&path).unwrap();
        let error = read_task_for_scan(&store.metadata_path()).unwrap_err();
        assert!(error.is::<UnsupportedRecord>() && error.to_string().contains("claude"));
        assert_eq!(fs::read(&path).unwrap(), before);
    };
    reject(&history);
    let mut metadata = store.read_metadata().unwrap();
    metadata.claude_acp_backed = true;
    store.replace_metadata(&metadata).unwrap();
    read_task_for_scan(&store.metadata_path()).unwrap();
    history[0]["actual"] = json!({"provider":"fake_claude"});
    reject(&history);
}

#[test]
fn artifact_store_reads_empty_harness_invocation_audits_as_empty() {
    let (_temp, store) = temp_store();
    store.acquire_execution_for_write("git", Some(1)).unwrap();
    let path = store.harness_invocations_path("git");

    assert_eq!(store.read_harness_invocations("git").unwrap(), Vec::new());

    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "").unwrap();
    assert_eq!(store.read_harness_invocations("git").unwrap(), Vec::new());

    fs::write(&path, " \n\t ").unwrap();
    assert_eq!(store.read_harness_invocations("git").unwrap(), Vec::new());

    fs::write(&path, "{not valid json").unwrap();
    let error = store.read_harness_invocations("git").unwrap_err();
    assert!(error.to_string().contains("parsing"), "{error:#}");
}

#[test]
fn lookup_only_path_getter_panics_without_recording_an_execution() {
    let (_temp, store) = temp_store();
    let before = store.read_metadata().unwrap().step_executions;

    assert!(std::panic::catch_unwind(|| store.artifact_path("plan")).is_err());

    let after = store.read_metadata().unwrap().step_executions;
    assert_eq!(after, before);
    assert!(after.is_empty());
}

#[test]
fn attempt_transcript_preserves_adjacent_stream_chunks() {
    let (_temp, store) = temp_store();

    store
        .append_attempt_transcript_segment("implement", 1, TranscriptStreamKind::Stdout, "abc")
        .unwrap();
    store
        .append_attempt_transcript_segment("implement", 1, TranscriptStreamKind::Stdout, "def\n")
        .unwrap();
    store
        .append_attempt_transcript_segment("implement", 1, TranscriptStreamKind::Stderr, "err")
        .unwrap();

    let source =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert_eq!(
        visible_transcript_stream_text(&source, TranscriptStreamKind::Stdout),
        "abcdef\n"
    );
    assert_eq!(
        visible_transcript_stream_text(&source, TranscriptStreamKind::Stderr),
        "err"
    );
    assert_eq!(visible_transcript_text(&source), "abcdef\nerr");
    assert!(!visible_transcript_text(&source).contains("abc\ndef"));
}

#[test]
fn attempt_transcript_joins_appended_fragments_only_on_read() {
    let (_temp, store) = temp_store();

    store
        .append_attempt_transcript_event("implement", 1, &TranscriptEvent::agent("hello"))
        .unwrap();
    let prefix = fs::read(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    store
        .append_attempt_transcript_event("implement", 1, &TranscriptEvent::agent(" world"))
        .unwrap();

    let source =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert!(source.as_bytes().starts_with(&prefix));
    assert_eq!(source.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 2);
    assert_eq!(
        decode_transcript_events(&source).unwrap(),
        Some(vec![TranscriptEvent::agent("hello world")])
    );

    let output = TranscriptEvent::tool_output(
        Some("process/outputDelta".to_owned()),
        Some("process".to_owned()),
        "out",
    );
    let output_delta = TranscriptEvent::tool_output(
        Some("process/outputDelta".to_owned()),
        Some("process".to_owned()),
        "put\n",
    );
    store
        .append_attempt_transcript_event("implement", 2, &output)
        .unwrap();
    store
        .append_attempt_transcript_event("implement", 2, &output_delta)
        .unwrap();

    let source =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 2)).unwrap();
    assert_eq!(source.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 2);
    assert_eq!(
        decode_transcript_events(&source).unwrap(),
        Some(vec![TranscriptEvent::tool_output(
            Some("process/outputDelta".to_owned()),
            Some("process".to_owned()),
            "output\n",
        )])
    );

    store
        .append_attempt_transcript_event(
            "implement",
            3,
            &TranscriptEvent::tool_output(
                Some("process/outputDelta".to_owned()),
                Some("process".to_owned()),
                "line 1\n",
            ),
        )
        .unwrap();
    store
        .append_attempt_transcript_event(
            "implement",
            3,
            &TranscriptEvent::tool_output(
                Some("process/outputDelta".to_owned()),
                Some("process".to_owned()),
                "line 2",
            ),
        )
        .unwrap();

    let source =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 3)).unwrap();
    assert_eq!(source.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 2);
    assert_eq!(
        decode_transcript_events(&source).unwrap(),
        Some(vec![TranscriptEvent::tool_output(
            Some("process/outputDelta".to_owned()),
            Some("process".to_owned()),
            "line 1\nline 2",
        )])
    );
}

#[test]
fn attempt_transcript_appends_non_coalescing_or_malformed_tails() {
    let (_temp, store) = temp_store();

    store
        .append_attempt_transcript_event("implement", 1, &TranscriptEvent::agent("answer"))
        .unwrap();
    store
        .append_attempt_transcript_event(
            "implement",
            1,
            &TranscriptEvent::tool_output(
                Some("process/outputDelta".to_owned()),
                Some("process".to_owned()),
                "tool\n",
            ),
        )
        .unwrap();
    let source =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert_eq!(source.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 2);
    assert_eq!(
        decode_transcript_events(&source).unwrap(),
        Some(vec![
            TranscriptEvent::agent("answer"),
            TranscriptEvent::tool_output(
                Some("process/outputDelta".to_owned()),
                Some("process".to_owned()),
                "tool\n",
            ),
        ])
    );

    store
        .acquire_execution_for_write("implement", Some(2))
        .unwrap();
    let malformed_path = store.attempt_transcript_artifact_path("implement", 2);
    ensure_parent_dir(malformed_path.as_std_path()).unwrap();
    fs::write(
        &malformed_path,
        "<!-- forgra:transcript-v3 not-hex -->\nlegacy tail\n",
    )
    .unwrap();
    store
        .append_attempt_transcript_event("implement", 2, &TranscriptEvent::agent("fresh"))
        .unwrap();
    let malformed = fs::read_to_string(&malformed_path).unwrap();
    assert!(malformed.contains("not-hex"));
    assert!(
        malformed.ends_with(&encode_transcript_event(&TranscriptEvent::agent("fresh")).unwrap())
    );
    assert_eq!(malformed.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 2);

    let mut torn = encode_transcript_event(&TranscriptEvent::agent("\u{1f600}"))
        .unwrap()
        .into_bytes();
    torn.truncate(torn.len() - 2);
    fs::write(&malformed_path, &torn).unwrap();
    store
        .append_attempt_transcript_event("implement", 2, &TranscriptEvent::agent("fresh"))
        .unwrap();
    let appended = fs::read(malformed_path).unwrap();
    assert!(appended.starts_with(&torn));
    assert!(
        appended.ends_with(
            encode_transcript_event(&TranscriptEvent::agent("fresh"))
                .unwrap()
                .as_bytes()
        )
    );
}

#[test]
fn artifact_store_covers_runtime_files() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = read_only_plan_step();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    assert_eq!(
        ArtifactStore::open(&target, metadata.id).unwrap().task_id(),
        metadata.id
    );
    assert_eq!(
        ArtifactStore::find_from(&target, metadata.id)
            .unwrap()
            .metadata_path(),
        store.metadata_path()
    );
    assert!(ArtifactStore::open(&target, Uuid::new_v4()).is_err());
    assert!(ArtifactStore::find_from(&target, Uuid::new_v4()).is_err());

    store.write_prompt("plan", "prompt").unwrap();
    store.write_logs("plan", "stdout", "stderr").unwrap();
    assert_eq!(
        fs::read_to_string(store.prompt_path("plan")).unwrap(),
        "prompt"
    );
    assert_eq!(
        fs::read_to_string(store.stdout_path("plan")).unwrap(),
        "stdout"
    );
    assert_eq!(
        fs::read_to_string(store.stderr_path("plan")).unwrap(),
        "stderr"
    );

    store
        .write_question("plan", &json!({"prompt": "continue?"}))
        .unwrap();
    assert_eq!(
        read_json::<Value>(store.question_path("plan")).unwrap()["prompt"],
        "continue?"
    );
    let saved_question = store.question_path("plan");
    store.remove_question("plan").unwrap();
    assert!(!store.question_path("plan").exists());
    assert!(
        store
            .read_metadata()
            .unwrap()
            .step("plan")
            .unwrap()
            .pending_question
            .is_none()
    );
    assert_eq!(
        read_json::<Value>(saved_question).unwrap(),
        json!({"prompt": "continue?"})
    );

    let schema = step.output_schema.clone();
    store
        .write_artifact("plan", &json!({"passed": true, "summary": "ok"}), &schema)
        .unwrap();
    assert_eq!(store.read_artifact("plan").unwrap()["summary"], "ok");
    assert!(store.artifact_path("plan").exists());
    assert!(store.write_markdown_artifact("empty", " \n\t").is_err());
}

#[test]
fn artifact_log_reads_return_errors_when_task_metadata_is_deleted() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = read_only_plan_step();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store.write_logs("plan", "stdout", "stderr").unwrap();
    fs::remove_file(store.metadata_path()).unwrap();

    for error in [
        store.read_logs("plan").unwrap_err(),
        store.read_log_tails("plan").unwrap_err(),
    ] {
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::NotFound
        );
    }
}

#[test]
fn history_events_record_optional_step_and_skip_empty_messages() {
    let (_temp, store) = temp_store();

    store.append_history_event("event", "", None).unwrap();
    assert!(!store.root().join("history").exists());
    store.append_history_event("event", "one\n", None).unwrap();
    store
        .append_history_event("event", "two\n", Some("plan"))
        .unwrap();

    for (name, message, step) in [
        ("event-0001.json", "one\n", None),
        ("event-0002.json", "two\n", Some("plan")),
    ] {
        let value: Value = read_json(store.root().join("history").join(name)).unwrap();
        let event: TaskHistoryEvent = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(event.message, message);
        assert_eq!(event.related_step_id.as_deref(), step);
        let mut expected =
            json!({"timestamp": event.timestamp, "kind": "event", "message": message});
        if let Some(step) = step {
            expected["related_step_id"] = json!(step);
        }
        assert_eq!(value, expected);
    }
}

#[test]
fn plan_revisions_snapshot_each_plan_and_select_the_latest_by_step() {
    let (_temp, store) = temp_store();

    store.write_markdown_artifact("plan", "# Plan v1").unwrap();
    let first = store
        .append_plan_revision("plan", "approve_plan", "needs work")
        .unwrap();
    assert_eq!(first.index, 1);
    assert_eq!(first.plan, "# Plan v1");
    store.write_markdown_artifact("plan", "# Plan v2").unwrap();
    let second = store
        .append_plan_revision("plan", "approve_plan", "still needs work")
        .unwrap();
    assert_eq!(second.index, 2);
    let latest = store.latest_plan_revision("plan").unwrap().unwrap();
    assert_eq!(latest.index, 2);
    assert_eq!(latest.plan, "# Plan v2");
    assert_eq!(latest.feedback, "still needs work");
    let saved = read_json::<PlanRevision>(store.plan_revision_path(1)).unwrap();
    assert_eq!(saved.plan, "# Plan v1");
    assert_eq!(saved.feedback, "needs work");
    assert!(store.latest_plan_revision("other").unwrap().is_none());
}

#[test]
fn review_reworks_keep_global_indices_when_filtered_by_implementation() {
    let (_temp, store) = temp_store();

    store
        .acquire_execution_for_write("review", Some(1))
        .unwrap();
    write_json(
        store.artifact_path("review"),
        &json!({"verdict": "block", "findings": []}),
    )
    .unwrap();
    let rework = store
        .append_review_rework("review", "implement", "fix review")
        .unwrap();
    assert_eq!(rework.index, 1);
    assert_eq!(
        store
            .latest_review_rework("implement")
            .unwrap()
            .unwrap()
            .index,
        1
    );
    write_json(
        store.artifact_path("review"),
        &json!({"verdict": "block", "findings": [{"message": "other"}]}),
    )
    .unwrap();
    store
        .append_review_rework("review", "other", "fix other")
        .unwrap();
    write_json(
        store.artifact_path("review"),
        &json!({"verdict": "block", "findings": [{"message": "again"}]}),
    )
    .unwrap();
    store
        .append_review_rework("review", "implement", "fix review again")
        .unwrap();
    assert_eq!(
        store
            .review_reworks_for_step("implement")
            .unwrap()
            .into_iter()
            .map(|rework| rework.index)
            .collect::<Vec<_>>(),
        [1, 3]
    );
    assert!(store.review_reworks_for_step("missing").unwrap().is_empty());
    assert_eq!(
        store
            .latest_review_rework("implement")
            .unwrap()
            .unwrap()
            .index,
        3
    );
}

#[test]
fn mixed_test_reworks_preserve_history_and_block_duplicate_indexes() {
    let (_temp, store) = temp_store();
    let history = task_history_dir(store.root());
    fs::create_dir_all(&history).unwrap();
    let old = history.join("check-rework-0001.json");
    write_json(
        &old,
        &json!({
            "index": 3, "check_step": "checks", "implement_step":"implement",
            "feedback":"old", "automatic":true, "checks":{"passed":false},
            "requested_at":OffsetDateTime::UNIX_EPOCH
        }),
    )
    .unwrap();
    let before = fs::read(&old).unwrap();
    assert!(store.latest_test_rework("implement").is_err());
    assert!(
        store
            .append_test_rework_from_value("tests", "implement", "new", true, json!({}))
            .is_err()
    );
    assert!(ArtifactStore::open(&store.storage_base().unwrap(), store.task_id()).is_err());
    assert!(read_execution_task_metadata_or_quarantine(&store.metadata_path(), "task").is_none());
    assert!(
        read_task_for_scan(&store.metadata_path())
            .unwrap_err()
            .is::<UnsupportedRecord>()
    );
    assert_eq!(fs::read(old).unwrap(), before);
}

#[test]
fn unsupported_acp_session_blocks_discovery_without_rewriting_files() {
    let (_temp, store) = temp_store();
    let path = store.root().join("acp-step.session.json");
    write_json(
        &path,
        &json!({
            "session_id": "test",
            "cwd": store.root(),
            "config": {"provider": {"extensible": true}}
        }),
    )
    .unwrap();
    assert!(read_task_for_scan(&store.metadata_path()).is_ok());
    let mut session: Value = read_json(&path).unwrap();
    session["provider"] = json!("claude");
    write_json(&path, &session).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(
        read_task_for_scan(&store.metadata_path())
            .unwrap_err()
            .is::<UnsupportedRecord>()
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    session.as_object_mut().unwrap().remove("provider");
    session["unexpected"] = json!(true);
    write_json(&path, &session).unwrap();
    let bytes = fs::read(&path).unwrap();
    let error = read_task_for_scan(&store.metadata_path()).unwrap_err();
    assert!(error.is::<UnsupportedRecord>());
    assert!(error.to_string().contains(path.as_str()));
    assert!(ArtifactStore::open(&store.storage_base().unwrap(), store.task_id()).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn test_reworks_persist_the_failed_commands_and_automatic_flag() {
    let (_temp, store) = temp_store();

    store.acquire_execution_for_write("tests", Some(1)).unwrap();
    write_json(
        store.artifact_path("tests"),
        &json!({
            "passed": false,
            "summary": "failed",
            "commands": [{
                "command": ["cargo", "fmt"],
                "status_code": 1,
                "success": false,
                "stdout": "out",
                "stderr": "err"
            }]
        }),
    )
    .unwrap();
    let test_rework = store
        .append_test_rework("tests", "implement", "fix tests", true)
        .unwrap();
    assert_eq!(test_rework.index, 1);
    assert!(test_rework.automatic);
    assert_eq!(test_rework.tests["commands"][0]["stderr"], "err");
    let saved = store.latest_test_rework("implement").unwrap().unwrap();
    assert_eq!(saved.index, 1);
    assert!(saved.automatic);
    assert_eq!(saved.tests, test_rework.tests);
    assert_eq!(store.test_reworks_for_step("tests").unwrap().len(), 1);
    assert!(store.test_reworks_for_step("other").unwrap().is_empty());
}

#[test]
fn retry_feedback_snapshots_the_step_artifact() {
    let (_temp, store) = temp_store();

    store
        .acquire_execution_for_write("implement", Some(1))
        .unwrap();
    write_json(
        store.artifact_path("implement"),
        &json!({"changed_files": ["src/lib.rs"], "validation_summary": "ok"}),
    )
    .unwrap();
    let retry = store
        .append_step_retry_feedback("implement", "try again")
        .unwrap();
    assert_eq!(retry.index, 1);
    let saved = store
        .latest_step_retry_feedback("implement")
        .unwrap()
        .unwrap();
    assert_eq!(saved.index, 1);
    assert_eq!(saved.feedback, "try again");
    assert_eq!(
        saved.artifact,
        json!({"changed_files": ["src/lib.rs"], "validation_summary": "ok"})
    );
}

#[test]
fn user_answers_preserve_kind_and_global_order_across_steps() {
    let (_temp, store) = temp_store();

    assert!(store.step_user_answers("question").unwrap().is_empty());
    store
        .append_step_user_answer("question", "first?", json!({"value": 1}))
        .unwrap();
    store
        .append_step_user_answer("other", "other?", json!({"value": 9}))
        .unwrap();
    store
        .append_step_user_answer("question", "second?", json!({"value": 2}))
        .unwrap();
    store
        .append_step_user_answer_with_kind(
            "question",
            "terminal?",
            json!({"value": 3}),
            StepUserAnswerKind::TerminalControl,
        )
        .unwrap();
    let answers = store.step_user_answers("question").unwrap();
    assert_eq!(
        answers
            .iter()
            .map(|answer| answer.index)
            .collect::<Vec<_>>(),
        [1, 3, 4]
    );
    assert_eq!(answers[0].kind, StepUserAnswerKind::Clarification);
    assert_eq!(answers[2].kind, StepUserAnswerKind::TerminalControl);
    assert_eq!(answers[2].answer, json!({"value": 3}));
    assert_eq!(store.step_user_answers("other").unwrap()[0].index, 2);
}

#[test]
fn patch_lookup_uses_execution_order_and_never_skips_a_broken_selection() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    for id in ["first", "second"] {
        let step = Step::ask_user::<GateResult>(id, "question?", vec![]).unwrap();
        metadata.steps.push(StepTaskMetadata::pending(&step));
    }
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    assert!(store.patch_path_for_step(&metadata, "first").is_err());
    metadata.steps[0].patch = Some("01-first/patch.patch".into());
    assert!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .is_err()
    );
    store.write_patch_artifacts("first", b"v1").unwrap();
    let snapshot = store.read_metadata().unwrap();
    store.write_patch_artifacts("second", b"v2").unwrap();
    store.write_final_patch(b"").unwrap();
    let second = store.patch_path("second");
    assert_eq!(
        store
            .patch_path_for_step(&snapshot, FINAL_PATCH_SELECTOR)
            .unwrap(),
        second
    );
    fs::remove_file(&second).unwrap();
    let error = store
        .patch_path_for_step(&snapshot, FINAL_PATCH_SELECTOR)
        .unwrap_err();
    assert!(error.to_string().contains(second.as_str()), "{error}");
    store.write_patch_artifacts("second", b"v2").unwrap();
    metadata = store.read_metadata().unwrap();
    metadata.steps[0].attempts = 2;
    store.replace_metadata(&metadata).unwrap();
    store.write_patch_artifacts("first", b"v3").unwrap();
    metadata = store.read_metadata().unwrap();
    metadata.step_executions.reverse();
    store.replace_metadata(&metadata).unwrap();
    let newest = store.root().join("03-first").join("patch.patch");
    store.write_final_patch(b"").unwrap();
    assert_eq!(
        store
            .patch_path_for_step(&snapshot, FINAL_PATCH_SELECTOR)
            .unwrap(),
        newest
    );
    assert_eq!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .unwrap(),
        newest
    );
    assert_eq!(
        store.patch_path_for_step(&metadata, "first").unwrap(),
        newest
    );
    fs::remove_file(&newest).unwrap();
    for selector in ["first", FINAL_PATCH_SELECTOR] {
        let error = store.patch_path_for_step(&metadata, selector).unwrap_err();
        assert!(error.to_string().contains(newest.as_str()), "{error}");
    }
    metadata.steps[0].patch = Some("01-first/patch.patch".into());
    assert!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .is_err()
    );
    store.write_final_patch(b"final").unwrap();
    assert_eq!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .unwrap(),
        store.final_patch_path()
    );
    metadata.id = Uuid::new_v4();
    assert!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .is_err()
    );
}

#[test]
fn auxiliary_names_are_validated_before_allocation_and_recovery_evidence_is_preserved() {
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    for name in [
        "",
        " ",
        ".",
        "..",
        "../outside",
        "C:relative",
        "bad\0name",
        "aux.txt",
        "name.",
        "name ",
        "output.json",
        "OUTPUT.MD",
        "plan.md",
        "prompt.md",
        "stdout.log",
        "stderr.log",
        "transcript.md",
        "classification.md",
        "labeling.md",
        "harness-invocations.json",
        "patch.patch",
        "delivery-rework.patch",
        "final.patch",
        "retry-preflight.patch",
        "pending-conflict.json",
        "pending-conflict.patch",
        "scope-input.patch",
        "scope-retry.txt",
        "CONFLICT-SCOPE.JSON",
        ".corrupt",
        "question-1.json",
        "answer-0001.json",
        "retry-0010.json",
        "retry-feedback-0010.json",
        "event-0001.json",
        "revision-10000.json",
        "rework-0001.json",
        "test-rework-0001.json",
    ] {
        assert!(
            store
                .write_step_auxiliary_text_artifact("git", name, "test")
                .is_err(),
            "{name}"
        );
        assert!(
            store
                .write_attempt_auxiliary_json_artifact("git", 1, name, &json!({}))
                .is_err(),
            "{name}"
        );
        assert!(
            store
                .write_execution_patch_file("git", name, b"patch")
                .is_err(),
            "{name}"
        );
    }
    assert!(store.read_metadata().unwrap().step_executions.is_empty());
    let path = store
        .write_execution_patch_file("git", "original.patch", b"original")
        .unwrap()
        .unwrap();
    assert!(
        store
            .write_execution_patch_file("git", "original.patch", b" \n")
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .write_step_auxiliary_text_artifact("git", "original.patch", "bad")
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(store.root().join(path)).unwrap(),
        "original"
    );
    for name in [
        "git_apply.log",
        "conflict_resolution_prompt.md",
        "readonly-worktree-warning-attempt-01.json",
    ] {
        store
            .write_step_auxiliary_text_artifact("git", name, "diagnostic")
            .unwrap();
    }
}

#[test]
fn prepared_workflow_requires_frozen_inputs_before_open_scan_or_cleanup() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    metadata.set_test_graph(WorkflowGraph::new(vec![read_only_plan_step()]).unwrap());
    metadata.status = TaskStatus::Completed;
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let path = store.metadata_path();
    for field in ["prompt_snapshot", "runtime_options"] {
        let mut value = serde_json::to_value(&metadata).unwrap();
        value.as_object_mut().unwrap().remove(field);
        write_json(&path, &value).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(
            ArtifactStore::open(&target, metadata.id)
                .unwrap_err()
                .is::<UnsupportedRecord>()
        );
        assert!(read_task_for_scan(&path).is_err());
        assert!(read_task_dependency_metadata(&target, metadata.id).is_err());
        assert_eq!(
            crate::task_runner::cleanup_tasks_older_than(
                &target,
                OffsetDateTime::now_utc() + time::Duration::days(1)
            )
            .unwrap(),
            0
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn earlier_execution_outputs_and_recovery_records_block_mixed_history() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step =
        Step::ask_user::<crate::workflows::types::ReviewResultV3>("review", "review?", vec![])
            .unwrap();
    metadata.set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let earlier = store
        .acquire_execution_for_write("review", Some(1))
        .unwrap();
    let latest = store
        .acquire_execution_for_write("review", Some(2))
        .unwrap();
    write_json(
        latest.output_path(StepArtifactFormat::Json),
        &json!({"blockers":[]}),
    )
    .unwrap();
    for (name, value) in [
        ("output.json", json!({"blockers":["retired"]})),
        (
            "rework-0001.json",
            json!({"index":1, "review_step":"review", "implement_step":"implement",
            "feedback":"fix it", "automatic":false, "review":{"blockers":[]},
            "requested_at":OffsetDateTime::UNIX_EPOCH, "destination":"implement"}),
        ),
        (GIT_CONFLICT_CONTINUATION_FILE, json!({"future":true})),
        (
            "retry-0001.json",
            json!({"index":1, "step":"checks", "feedback":"", "error":"failed",
            "automatic":true, "requested_at":OffsetDateTime::UNIX_EPOCH}),
        ),
        (
            "retry-feedback-0001.json",
            json!({"index":1, "step":"other", "feedback":"",
            "artifact":{}, "requested_at":OffsetDateTime::UNIX_EPOCH}),
        ),
        (
            "answer-0001.json",
            json!({"index":1, "step":"other", "question":"?", "answer":{},
            "kind":"clarification", "answered_at":OffsetDateTime::UNIX_EPOCH}),
        ),
    ] {
        let path = earlier.root().join(name);
        write_json(&path, &value).unwrap();
        let before = fs::read(&path).unwrap();
        let error = ArtifactStore::open(&target, metadata.id).unwrap_err();
        assert!(
            error.is::<UnsupportedRecord>() && error.to_string().contains(name),
            "{error:#}"
        );
        assert!(read_task_for_scan(&store.metadata_path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::remove_file(path).unwrap();
    }
    ArtifactStore::open(&target, metadata.id).unwrap();
}

#[test]
fn relative_store_validates_main_and_auxiliary_transcripts() {
    let temp = tempfile::tempdir_in(".").unwrap();
    let base = Utf8Path::from_path(temp.path()).unwrap();
    let relative = Utf8Path::new(base.file_name().unwrap());
    let mut task = TaskMetadata::new("plan", base.to_owned(), None, TaskKind::Workflow, 1);
    task.record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
    let request = TranscriptRequest::classification(1);
    task.step_executions[0]
        .transcripts
        .push(AuxiliaryTranscript {
            request,
            status: TranscriptStatus::Completed,
        });
    let store = ArtifactStore::create(base, &task).unwrap();
    let execution = &task.step_executions[0];
    let event = TranscriptEvent::agent("activity");
    store
        .append_auxiliary_event(execution, request, &event)
        .unwrap();
    let execution_root = store.root().join(&execution.execution_dir);
    assert!(execution_root.join("classification.md").is_file());
    assert!(!execution_root.join("classification-transcript.md").exists());
    ArtifactStore::open(relative, task.id).unwrap();
    store
        .append_attempt_transcript_event("plan", 1, &event)
        .unwrap();
    ArtifactStore::open(relative, task.id).unwrap();
    ArtifactStore::open(base, task.id).unwrap();

    let path = store
        .root()
        .join(&execution.execution_dir)
        .join(request.filename());
    fs::write(path, "<!-- forgra:transcript-v2 00 -->").unwrap();
    assert!(
        ArtifactStore::open(relative, task.id)
            .unwrap_err()
            .is::<UnsupportedRecord>()
    );
}

#[test]
fn unsupported_transcript_is_preserved_but_quoted_markers_are_text() {
    let (_temp, store) = temp_store();
    let marker = "<!-- forgra:transcript-v2 00 -->";
    let event = TranscriptEvent::agent(marker);
    store
        .append_attempt_transcript_event("plan", 1, &event)
        .unwrap();
    let path = store.attempt_transcript_artifact_path("plan", 1);
    read_task_for_scan(&store.metadata_path()).unwrap();
    let mixed = format!("{}{marker}", fs::read_to_string(&path).unwrap());
    fs::write(&path, &mixed).unwrap();
    assert!(
        read_task_for_scan(&store.metadata_path())
            .unwrap_err()
            .is::<UnsupportedRecord>()
    );
    assert!(
        store
            .append_attempt_transcript_event("plan", 1, &event)
            .is_err()
    );
    assert_eq!(fs::read_to_string(path).unwrap(), mixed);
}

#[test]
fn invalid_saved_handoffs_report_the_step_and_path_and_remain_repairable() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = Step::ask_user::<GateResult>("gate", "passed?", vec![]).unwrap();
    metadata.set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_artifact("gate", &json!({"passed":true, "summary":"yes"}), &json!({}))
        .unwrap();
    assert_eq!(store.read_artifact("gate").unwrap()["passed"], true);
    let path = store.artifact_path("gate");
    for text in ["{", r#"{"summary":"missing passed"}"#] {
        fs::write(&path, text).unwrap();
        let error = store.read_artifact("gate").unwrap_err().to_string();
        assert!(
            error.contains("gate") && error.contains(path.as_str()),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    metadata = store.read_metadata().unwrap();
    metadata.graph = None;
    store.replace_metadata(&metadata).unwrap();
    assert_eq!(
        store.read_artifact("gate").unwrap()["summary"],
        "missing passed"
    );
    store.write_markdown_artifact("plan", "# Plan").unwrap();
    let path = store.artifact_path_with_format("plan", StepArtifactFormat::Markdown);
    fs::write(&path, "  \r\n").unwrap();
    let error = store
        .read_markdown_artifact("plan")
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("plan") && error.contains(path.as_str()),
        "{error}"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "  \r\n");
}

#[test]
fn artifact_store_covers_patch_lookup() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = read_only_plan_step();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    let patch_rel = store
        .write_patch_artifacts("plan", b"diff --git a/file b/file\n")
        .unwrap();
    assert_eq!(patch_rel.as_deref(), Some("01-plan/patch.patch"));
    assert_eq!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .unwrap(),
        store.final_patch_path()
    );
    remove_file_if_exists(store.final_patch_path()).unwrap();
    metadata.steps[0].patch = patch_rel;
    assert_eq!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .unwrap(),
        store.patch_path("plan")
    );
    assert_eq!(
        store.patch_path_for_step(&metadata, "plan").unwrap(),
        store.patch_path("plan")
    );
    store.write_patch_artifacts("plan", b"").unwrap();
    metadata = store.read_metadata().unwrap();
    assert!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .unwrap_err()
            .to_string()
            .contains("does not contain a patch")
    );
}

#[test]
fn artifact_store_paths_cover_runtime_fallbacks() {
    let (_temp, store) = temp_store();
    for dir in ["artifacts", "logs", "patches", "prompts", "questions"] {
        assert!(!store.root().join(dir).exists(), "{dir}");
    }

    assert_eq!(store.attachments_dir(), store.root().join(ATTACHMENTS_DIR));
    store.acquire_execution_for_write("plan", Some(1)).unwrap();
    assert_eq!(
        store.transcript_artifact_path("plan"),
        store.root().join("01-plan").join("transcript.md")
    );
    store.acquire_execution_for_write("plan", Some(2)).unwrap();
    assert_eq!(
        store.attempt_transcript_artifact_path("plan", 2),
        store.root().join("02-plan").join("transcript.md")
    );
    assert_eq!(
        store.final_patch_path(),
        store.root().join(FINAL_PATCH_FILE)
    );
    assert_eq!(
        store
            .write_execution_patch_file("plan", "manual.patch", b"diff --git a/a b/a\n")
            .unwrap()
            .as_deref(),
        Some("01-plan/manual.patch")
    );
    assert!(
        store
            .write_execution_patch_file("plan", "nested/manual.patch", b"diff --git a/a b/a\n")
            .unwrap_err()
            .to_string()
            .contains("path separators")
    );
}

#[test]
fn concurrent_creation_and_first_writes_preserve_unique_execution_identities() {
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let barrier = Barrier::new(2);
    let results = thread::scope(|scope| {
        let create = || {
            barrier.wait();
            ArtifactStore::create(&target, &metadata)
        };
        let other = scope.spawn(create);
        [create(), other.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let store = ArtifactStore::open(&target, metadata.id).unwrap();
    let barrier = Barrier::new(8);
    thread::scope(|scope| {
        for step in ["one", "two", "three", "four", "one", "two", "three", "four"] {
            let barrier = &barrier;
            let store = &store;
            scope.spawn(move || {
                barrier.wait();
                store.acquire_execution_for_write(step, None).unwrap();
            });
        }
    });
    let current = store.read_metadata().unwrap();
    assert_eq!(current.step_executions.len(), 4);
    for step in ["one", "two", "three", "four"] {
        assert!(current.step_execution(step, 1).is_some());
    }
    assert!(ArtifactStore::create(&target, &metadata).is_err());
    assert_eq!(
        store.read_metadata().unwrap().step_executions,
        current.step_executions
    );
}

#[test]
fn allocation_rejects_unclaimed_directories_but_recovers_a_retained_step_pointer() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = Step::ask_user::<GateResult>("git", "question?", vec![]).unwrap();
    metadata.steps.push(StepTaskMetadata::pending(&step));
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let patch = store.write_patch_artifacts("git", b"saved").unwrap();
    store.replace_metadata(&metadata).unwrap();
    assert!(store.write_patch_artifacts("git", b"new").is_err());
    assert!(store.read_metadata().unwrap().step_executions.is_empty());
    metadata.steps[0].patch = patch;
    store.replace_metadata(&metadata).unwrap();
    store.write_artifact("git", &json!({}), &json!({})).unwrap();
    assert_eq!(
        fs::read_to_string(store.patch_path("git")).unwrap(),
        "saved"
    );
    assert_eq!(store.read_metadata().unwrap().step_executions.len(), 1);
}

#[test]
fn runtime_starts_check_directories_before_publishing_and_protect_retry_evidence() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = Step::ask_user::<GateResult>("implement", "question?", vec![]).unwrap();
    metadata.steps.push(StepTaskMetadata::pending(&step));
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let now = OffsetDateTime::now_utc();
    let mut proposed = metadata.clone();
    proposed.record_step_execution_start("implement", 1, now);
    let dir = store.root().join("01-implement");
    let prompt = dir.join("prompt.md");
    write_atomic_text(&prompt, "saved").unwrap();
    assert!(
        store
            .write_runtime_metadata_preserving_user_fields(&mut proposed)
            .is_err()
    );
    assert!(store.write_prompt("implement", "replacement").is_err());
    assert_eq!(fs::read_to_string(&prompt).unwrap(), "saved");
    assert!(store.read_metadata().unwrap().step_executions.is_empty());

    // The runner stages retry files before it commits metadata.
    store.write_prompt("plan", "first").unwrap();
    metadata = store.read_metadata().unwrap();
    let sequence = metadata.record_step_execution_start("implement", 1, now);
    let retry = store.root().join("02-implement/implementation-retry.json");
    write_json(&retry, &1).unwrap();
    metadata.steps[0].retry_state.implementation_retry_execution = Some(sequence);
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    assert!(write_json(&retry, &2).is_err());
    assert_eq!(read_json::<u32>(&retry).unwrap(), 1);
    let original = store.root().join("02-implement/retry-preflight.patch");
    write_atomic_text(&original, "original").unwrap();
    let replay = store.root().join("03-implement/retry-preflight.patch");
    metadata.record_step_execution_start("implement", 2, now);
    write_atomic_text(&replay, "original").unwrap();
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    assert!(write_atomic_text(&replay, "replacement").is_err());
    assert_eq!(fs::read_to_string(&replay).unwrap(), "original");
}

#[test]
fn conflicting_runtime_executions_and_sequence_exhaustion_do_not_overwrite_history() {
    let (_temp, target) = temp_utf8_dir();
    let mut stale = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &stale).unwrap();
    store.write_prompt("first", "saved").unwrap();
    let saved = fs::read(store.metadata_path()).unwrap();
    stale.record_step_execution_start("other", 1, OffsetDateTime::now_utc());
    assert!(
        store
            .write_runtime_metadata_preserving_user_fields(&mut stale)
            .is_err()
    );
    let mut collision = store.read_metadata().unwrap();
    collision.record_step_execution_start("other", 1, OffsetDateTime::now_utc());
    collision.step_executions[1].execution_dir = "01-FIRST".to_owned();
    assert!(
        store
            .write_runtime_metadata_preserving_user_fields(&mut collision)
            .is_err()
    );
    collision.step_executions[1].execution_dir = "02-other".to_owned();
    collision.step_executions[1].sequence = 1;
    assert!(
        store
            .write_runtime_metadata_preserving_user_fields(&mut collision)
            .is_err()
    );
    assert_eq!(fs::read(store.metadata_path()).unwrap(), saved);
    let mut full = store.read_metadata().unwrap();
    full.step_executions[0].sequence = u32::MAX;
    store.replace_metadata(&full).unwrap();
    assert!(store.acquire_execution_for_write("first", None).is_ok());
    assert!(store.write_prompt("second", "new").is_err());
    assert_eq!(
        fs::read_to_string(store.prompt_path("first")).unwrap(),
        "saved"
    );
    assert_eq!(
        store.read_metadata().unwrap().step_executions,
        full.step_executions
    );
    // A proposal made before another writer reached the limit must not fill
    // an apparent gap in the saved execution list.
    let mut stale = full.clone();
    stale.step_executions.clear();
    stale.record_step_execution_start("other", 1, OffsetDateTime::now_utc());
    assert!(
        store
            .write_runtime_metadata_preserving_user_fields(&mut stale)
            .is_err()
    );
    let retry = store.root().join("01-first/implementation-retry.json");
    write_json(&retry, &1).unwrap();
    let proposed = full.record_step_execution_start("first", 2, OffsetDateTime::now_utc());
    assert!(full.execution(proposed).is_none());
    assert!(
        store
            .write_runtime_metadata_preserving_user_fields(&mut full)
            .is_err()
    );
    assert_eq!(read_json::<i32>(&retry).unwrap(), 1);
    assert_eq!(store.read_metadata().unwrap().step_executions.len(), 1);
}

#[test]
fn conflict_scope_question_and_review_publish_in_one_metadata_write() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = read_only_plan_step();
    metadata.steps.push(StepTaskMetadata::pending(&step));
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let dir = store
        .acquire_execution_for_write("plan", None)
        .unwrap()
        .root();
    let review = ConflictReview {
        execution: 2,
        digest: [1; 32],
        decision: ConflictReviewDecision::Pending,
        original_sha256: Some([2; 32]),
        repair_execution: None,
    };
    metadata.steps[0].retry_state.conflict_review = Some(review);
    let fail = set_before_persist_fault_hook(|path| {
        if path.ends_with("task.json") {
            bail!("interrupted at publication");
        }
        Ok(())
    });
    assert!(
        store
            .publish_waiting_question(&mut metadata, "plan", &1)
            .is_err()
    );
    drop(fail);
    let interrupted = store.read_metadata().unwrap();
    assert!(interrupted.steps[0].pending_question.is_none());
    assert!(interrupted.steps[0].retry_state.conflict_review.is_none());
    assert_eq!(read_json::<i32>(dir.join("question-0001.json")).unwrap(), 1);

    let writes = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = writes.clone();
    let _guard = set_before_persist_fault_hook(move |path| {
        if path.ends_with("task.json") {
            count.set(count.get() + 1);
        }
        Ok(())
    });
    store
        .publish_waiting_question(&mut metadata, "plan", &2)
        .unwrap();
    assert_eq!(writes.get(), 1);
    let saved = store.read_metadata().unwrap();
    assert_eq!(saved.status, TaskStatus::WaitingForUser);
    assert_eq!(saved.steps[0].status, StepStatus::WaitingForUser);
    assert_eq!(saved.steps[0].retry_state.conflict_review, Some(review));
    assert_eq!(store.question_path("plan"), dir.join("question-0002.json"));
}

#[test]
fn concurrent_questions_retain_every_file_and_commit_the_latest_pointer() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = Step::ask_user::<GateResult>("ask", "question?", vec![]).unwrap();
    metadata.steps.push(StepTaskMetadata::pending(&step));
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let barrier = Barrier::new(8);
    thread::scope(|scope| {
        for value in 1..=8 {
            let store = &store;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                let path = store.write_question("ask", &value).unwrap();
                assert_eq!(read_json::<i32>(store.root().join(path)).unwrap(), value);
            });
        }
    });
    let dir = store.latest_execution("ask").unwrap().root();
    assert_eq!(store.question_path("ask"), dir.join("question-0008.json"));
    let guard = set_before_persist_fault_hook(|path| {
        if path.ends_with("task.json") {
            bail!("pointer failure");
        }
        Ok(())
    });
    assert!(store.write_question("ask", &9).is_err());
    drop(guard);
    assert_eq!(store.question_path("ask"), dir.join("question-0008.json"));
    assert_eq!(read_json::<i32>(dir.join("question-0009.json")).unwrap(), 9);
    assert_eq!(
        store.write_question("ask", &10).unwrap(),
        "01-ask/question-0010.json"
    );
}

#[test]
fn step_user_answer_appends_are_concurrency_safe() {
    const APPEND_COUNT: usize = 32;

    let (_temp, store) = temp_store();
    let store = Arc::new(store);
    let barrier = Arc::new(Barrier::new(APPEND_COUNT + 1));

    let mut handles = Vec::new();
    for payload_id in 0..APPEND_COUNT {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            store
                .append_step_user_answer(
                    "question",
                    &format!("question {payload_id}?"),
                    json!({ "payload": payload_id }),
                )
                .map_err(|error| error.to_string())
        }));
    }

    barrier.wait();

    let mut returned_indices = Vec::new();
    for handle in handles {
        let answer = handle.join().unwrap().unwrap();
        returned_indices.push(answer.index);
    }
    returned_indices.sort_unstable();
    assert_eq!(returned_indices, (1..=APPEND_COUNT).collect::<Vec<_>>());

    let answers = store.step_user_answers("question").unwrap();
    assert_eq!(answers.len(), APPEND_COUNT);
    assert_eq!(
        answers
            .iter()
            .map(|answer| answer.index)
            .collect::<Vec<_>>(),
        (1..=APPEND_COUNT).collect::<Vec<_>>()
    );

    let mut payloads = answers
        .iter()
        .map(|answer| answer.answer["payload"].as_u64().unwrap() as usize)
        .collect::<Vec<_>>();
    payloads.sort_unstable();
    assert_eq!(payloads, (0..APPEND_COUNT).collect::<Vec<_>>());

    let answer_dir = store.latest_execution("question").unwrap().root();
    let file_count = fs::read_dir(answer_dir)
        .unwrap()
        .filter(|entry| {
            let entry = entry.as_ref().unwrap();
            entry.file_type().unwrap().is_file()
                && entry.path().extension().and_then(|ext| ext.to_str()) == Some("json")
        })
        .count();
    assert_eq!(file_count, APPEND_COUNT);
}

#[test]
fn artifact_store_rejects_invalid_step_ids_at_result_boundaries() {
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let schema = json!({"type": "object"});

    for step_id in [
        "bad/id",
        r"bad\id",
        ".",
        "..",
        "C:",
        r"C:\repo",
        r"\\?\C:\repo",
        r"\\server\share",
        "bad id",
        "bad\nid",
        "Plan",
        FINAL_PATCH_SELECTOR,
    ] {
        for error in [
            store.write_prompt(step_id, "prompt").unwrap_err(),
            store
                .write_artifact(step_id, &json!({}), &schema)
                .unwrap_err(),
            store.write_patch_artifacts(step_id, b"").unwrap_err(),
        ] {
            assert!(
                error.to_string().contains("step id"),
                "{step_id:?}: {error:#}"
            );
        }
        if step_id != FINAL_PATCH_SELECTOR {
            let error = store.patch_path_for_step(&metadata, step_id).unwrap_err();
            assert!(
                error.to_string().contains("step id"),
                "{step_id:?}: {error:#}"
            );
        }
    }

    store
        .write_final_patch(b"diff --git a/file b/file\n")
        .unwrap();
    assert_eq!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .unwrap(),
        store.final_patch_path()
    );
}

#[test]
fn retry_histories_only_consume_exact_names_and_reserve_both_indices() {
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_artifact("step", &json!({}), &json!({}))
        .unwrap();
    let feedback = store
        .append_step_retry_feedback("step", "try again")
        .unwrap();
    let dir = store.latest_execution("step").unwrap().root();
    for name in [
        "retry-other.json",
        "retry-+40.json",
        "retry-100.json.bak",
        "retry-100.json.old.json",
    ] {
        fs::write(dir.join(name), "{").unwrap();
    }
    let mut retry = store
        .append_failure_retry("step", "first", "error", false)
        .unwrap();
    assert_eq!((feedback.index, retry.index), (1, 1));
    assert_eq!(
        store
            .latest_step_retry_feedback("step")
            .unwrap()
            .unwrap()
            .feedback,
        "try again"
    );
    assert!(!dir.join(".corrupt").exists());
    retry.index = 7;
    write_json(dir.join("retry-0001.json"), &retry).unwrap();
    retry.index = 2;
    write_json(dir.join("retry-0005.json"), &retry).unwrap();
    assert_eq!(
        store
            .failure_retries_for_step("step")
            .unwrap()
            .iter()
            .map(|r| r.index)
            .collect::<Vec<_>>(),
        [2, 7]
    );
    assert_eq!(
        store
            .append_failure_retry("step", "", "", false)
            .unwrap()
            .index,
        8
    );
    retry.index = 3;
    write_json(dir.join("retry-0011.json"), &retry).unwrap();
    assert_eq!(
        store
            .append_failure_retry("step", "", "", false)
            .unwrap()
            .index,
        12
    );
    fs::write(dir.join("retry-0015.json"), [0xff]).unwrap();
    assert_eq!(
        store
            .append_failure_retry("step", "", "", false)
            .unwrap()
            .index,
        16
    );
    let misplaced = dir.join(".corrupt/retry-feedback-0020.json.old.corrupt");
    write_json(&misplaced, &feedback).unwrap();
    assert_eq!(
        store
            .append_failure_retry("step", "", "", false)
            .unwrap()
            .index,
        17
    );
    assert_eq!(
        store.append_step_retry_feedback("step", "").unwrap().index,
        21
    );
    assert_eq!(
        read_json::<StepRetryFeedback>(misplaced).unwrap().feedback,
        "try again"
    );
}

#[test]
fn history_read_failure_is_reported_without_quarantine() {
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let dir = store
        .acquire_execution_for_write("step", None)
        .unwrap()
        .root();
    let path = dir.join("retry-0001.json");
    fs::create_dir_all(&path).unwrap();
    assert!(store.failure_retries_for_step("step").is_err());
    assert!(store.append_failure_retry("step", "", "", false).is_err());
    assert!(path.is_dir());
    assert!(!dir.join(".corrupt").exists());
}

#[test]
#[cfg(windows)]
fn locked_history_file_stops_reads_and_appends_without_moving_the_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .append_failure_retry("step", "saved", "", false)
        .unwrap();
    let path = store.failure_retry_path(1);
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let err = store.failure_retries_for_step("step").unwrap_err();
    assert!(err.is::<std::io::Error>());
    assert!(store.append_failure_retry("step", "", "", false).is_err());
    drop(held);
    assert_eq!(read_json::<FailureRetry>(&path).unwrap().feedback, "saved");
    assert!(!path.parent().unwrap().join(".corrupt").exists());
}

#[test]
fn all_numbered_writes_reject_collisions_and_exhaustion() {
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let dir = store
        .acquire_execution_for_write("step", None)
        .unwrap()
        .root();
    let history = task_history_dir(store.root());
    let append = |prefix| match prefix {
        "event" => store.append_history_event("test", "message", None),
        "question" => store.write_question("step", &json!({})).map(drop),
        _ => store.append_failure_retry("step", "", "", false).map(drop),
    };
    for (prefix, root) in [("event", &history), ("question", &dir), ("retry", &dir)] {
        let file = root.join(format!("{prefix}-0001.json"));
        let guard = set_before_persist_fault_hook({
            let file = file.clone();
            move |path| {
                if file.as_std_path() == path {
                    fs::write(path, "concurrent")?;
                }
                Ok(())
            }
        });
        assert!(append(prefix).is_err());
        drop(guard);
        assert_eq!(fs::read_to_string(&file).unwrap(), "concurrent");
        fs::create_dir_all(root.join(".corrupt")).unwrap();
        let reserved = root.join(format!(".corrupt/{prefix}-{}.json.old.corrupt", usize::MAX));
        fs::write(&reserved, "saved").unwrap();
        assert!(format!("{:#}", append(prefix).unwrap_err()).contains("exhausted"));
        assert_eq!(fs::read_to_string(reserved).unwrap(), "saved");
    }
}

#[test]
fn corrupt_numbered_history_is_quarantined_and_index_not_reused() {
    let (_temp, store) = temp_store();

    store.write_markdown_artifact("plan", "# Plan v1").unwrap();
    let first = store
        .append_plan_revision("plan", "approve_plan", "needs work")
        .unwrap();
    assert_eq!(first.index, 1);

    let corrupt_path = store.plan_revision_path(3);
    fs::write(&corrupt_path, "{").unwrap();
    let latest = store.latest_plan_revision("plan").unwrap().unwrap();
    assert_eq!(latest.index, 1);
    assert!(!corrupt_path.exists());
    assert!(
        fs::read_dir(corrupt_path.parent().unwrap().join(".corrupt"))
            .unwrap()
            .any(
                |entry| entry
                    .unwrap()
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("revision-0003.json.")
                        && name.ends_with(".corrupt"))
            )
    );

    store.write_markdown_artifact("plan", "# Plan v2").unwrap();
    let second = store
        .append_plan_revision("plan", "approve_plan", "still needs work")
        .unwrap();
    assert_eq!(second.index, 4);
    assert_eq!(
        store.latest_plan_revision("plan").unwrap().unwrap().index,
        4
    );
}

#[test]
fn artifact_store_persists_task_status_transitions() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    store
        .set_task_status(&mut metadata, TaskStatus::Completed)
        .unwrap();

    assert_eq!(metadata.status, TaskStatus::Completed);
    assert!(metadata.updated_at > OffsetDateTime::UNIX_EPOCH);
    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.status, TaskStatus::Completed);
    assert_eq!(loaded.updated_at, metadata.updated_at);
}

#[test]
fn artifact_store_runtime_metadata_writes_preserve_user_owned_fields() {
    let (_temp, target) = temp_utf8_dir();
    let mut runtime_metadata =
        TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &runtime_metadata).unwrap();
    let mut user_metadata = store.read_metadata().unwrap();
    user_metadata.labels = vec!["review".to_owned()];
    user_metadata.favorite = true;
    store.replace_metadata(&user_metadata).unwrap();

    runtime_metadata.labels = vec!["runtime".to_owned()];
    runtime_metadata.favorite = false;
    runtime_metadata.set_status(TaskStatus::Running);
    store
        .write_runtime_metadata_preserving_user_fields(&mut runtime_metadata)
        .unwrap();

    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.status, TaskStatus::Running);
    assert_eq!(loaded.labels, user_metadata.labels);
    assert_eq!(loaded.favorite, user_metadata.favorite);
    assert_eq!(runtime_metadata.labels, loaded.labels);
    assert_eq!(runtime_metadata.favorite, loaded.favorite);
}

#[test]
fn artifact_store_runtime_metadata_writes_preserve_background_tracker_source_and_claim() {
    let (_temp, target) = temp_utf8_dir();
    let mut runtime_metadata = TaskMetadata::new(
        "plan_implement_review",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    crate::task_options::TaskOptions::default()
        .apply_to_fresh_metadata(&mut runtime_metadata)
        .unwrap();
    let store = ArtifactStore::create(&target, &runtime_metadata).unwrap();

    // Simulate background local issue creation + claiming updating disk metadata
    // while TaskRunner still holds an older unlinked in-memory snapshot.
    let github = crate::github::GitHubTaskSource {
        repo: crate::github::GitHubRepo::parse("owner/repo").unwrap(),
        issue_id: 500,
        issue_number: 55,
        issue_url: "https://github.com/owner/repo/issues/55".to_owned(),
        original_labels: vec!["forgra".to_owned()],
        labels: vec!["forgra".to_owned()],
        label_colors: Default::default(),
    };
    let mut source = crate::connectors::TrackerItemSource::from_github_task_source(
        Some("github".to_owned()),
        &github,
    );
    source.locally_created = true;
    source.remote_status = Some("in-progress".to_owned());
    source.remote_assignees = vec!["alice".to_owned()];
    let claim = TaskTrackerClaim {
        connector_id: "github".to_owned(),
        provider: crate::connectors::TrackerProvider::GitHub,
        remote_id: "500".to_owned(),
        remote_key: "55".to_owned(),
        url: github.issue_url.clone(),
        status_set: Some("in-progress".to_owned()),
        assigned_to: Some("alice".to_owned()),
        claimed_at: OffsetDateTime::now_utc(),
        warnings: Vec::new(),
    };
    store
        .mutate_current_metadata(|current| {
            current.tracker_source = Some(source.clone());
            current.github_source = Some(github.clone());
            current.tracker_claim = Some(claim.clone());
            current.labels = vec!["forgra".to_owned()];
            if let Some(opts) = current.runtime_options.as_mut() {
                *opts = opts
                    .clone()
                    .with_tracker_source(source.clone())
                    .with_github_source(github.clone());
            }
            Ok(true)
        })
        .unwrap();

    // Active TaskRunner writes step progress from its stale unlinked copy.
    runtime_metadata.set_status(TaskStatus::Running);
    store
        .write_runtime_metadata_preserving_user_fields(&mut runtime_metadata)
        .unwrap();

    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.status, TaskStatus::Running);
    assert_eq!(loaded.tracker_source.as_ref(), Some(&source));
    assert_eq!(loaded.github_source.as_ref(), Some(&github));
    assert_eq!(loaded.tracker_claim.as_ref(), Some(&claim));
    assert_eq!(
        loaded
            .runtime_options
            .as_ref()
            .and_then(|o| o.tracker_source()),
        Some(&source)
    );
    assert_eq!(
        loaded
            .runtime_options
            .as_ref()
            .and_then(|o| o.github_source()),
        Some(&github)
    );
    assert_eq!(runtime_metadata.tracker_source.as_ref(), Some(&source));
    assert_eq!(runtime_metadata.tracker_claim.as_ref(), Some(&claim));

    // A subsequent remote label sync updates labels/colors on disk while TaskRunner still holds
    // the pre-sync runtime_options tracker_source/github_source; stale runtime writes must preserve
    // the synced labels/colors on both top-level metadata and runtime_options.
    let mut synced_source = source.clone();
    synced_source.original_labels.push("bug".to_owned());
    synced_source.labels.push("bug".to_owned());
    synced_source
        .label_colors
        .insert("bug".to_owned(), "#d73a4a".to_owned());
    let mut synced_github = github.clone();
    synced_github.original_labels.push("bug".to_owned());
    synced_github.labels.push("bug".to_owned());
    synced_github
        .label_colors
        .insert("bug".to_owned(), "#d73a4a".to_owned());
    store
        .mutate_current_metadata(|current| {
            current.labels.push("bug".to_owned());
            current.tracker_source = Some(synced_source.clone());
            current.github_source = Some(synced_github.clone());
            if let Some(opts) = current.runtime_options.as_mut() {
                *opts = opts
                    .clone()
                    .with_tracker_source(synced_source.clone())
                    .with_github_source(synced_github.clone());
            }
            Ok(true)
        })
        .unwrap();

    runtime_metadata.set_status(TaskStatus::WaitingForUser);
    store
        .write_runtime_metadata_preserving_user_fields(&mut runtime_metadata)
        .unwrap();
    let loaded_after_sync = store.read_metadata().unwrap();
    assert_eq!(
        loaded_after_sync.tracker_source.as_ref(),
        Some(&synced_source)
    );
    assert_eq!(
        loaded_after_sync.github_source.as_ref(),
        Some(&synced_github)
    );
    assert_eq!(
        loaded_after_sync
            .runtime_options
            .as_ref()
            .and_then(|o| o.tracker_source()),
        Some(&synced_source)
    );
    assert_eq!(
        loaded_after_sync
            .runtime_options
            .as_ref()
            .and_then(|o| o.github_source()),
        Some(&synced_github)
    );
}

#[test]
fn artifact_store_favorite_updates_do_not_touch_updated_at() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    metadata.updated_at = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(30);
    let original_updated_at = metadata.updated_at;
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    let favorited = store.toggle_favorite().unwrap();
    assert!(favorited.favorite);
    assert_eq!(favorited.updated_at, original_updated_at);
    let loaded = store.read_metadata().unwrap();
    assert!(loaded.favorite);
    assert_eq!(loaded.updated_at, original_updated_at);

    let unfavorited = store.set_favorite(false).unwrap();
    assert!(!unfavorited.favorite);
    assert_eq!(unfavorited.updated_at, original_updated_at);
    let loaded = store.read_metadata().unwrap();
    assert!(!loaded.favorite);
    assert_eq!(loaded.updated_at, original_updated_at);
}

#[test]
fn artifact_store_replace_metadata_replaces_user_owned_fields() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    metadata.labels = vec!["review".to_owned()];
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    metadata.labels = vec!["runtime".to_owned()];
    metadata.set_status(TaskStatus::Running);
    store.replace_metadata(&metadata).unwrap();

    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.status, TaskStatus::Running);
    assert_eq!(loaded.labels, vec!["runtime"]);
}

#[test]
fn artifact_store_runtime_metadata_writes_preserve_concurrent_label_updates() {
    let (_temp, target) = temp_utf8_dir();
    let mut runtime_metadata =
        TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &runtime_metadata).unwrap();
    store
        .update_labels(|labels| {
            labels.push("review".to_owned());
            Ok(())
        })
        .unwrap();

    runtime_metadata.set_status(TaskStatus::Running);
    store
        .write_runtime_metadata_preserving_user_fields(&mut runtime_metadata)
        .unwrap();

    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.status, TaskStatus::Running);
    assert_eq!(loaded.labels, vec!["review"]);
}

#[test]
fn artifact_store_metadata_lock_tolerates_stale_lock_file() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    std::fs::write(
        forgra_root(&target)
            .join("task-locks")
            .join(format!("{}.lock", metadata.id)),
        "stale",
    )
    .unwrap();

    metadata.set_status(TaskStatus::Running);
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    store
        .update_labels(|labels| {
            labels.push("review".to_owned());
            Ok(())
        })
        .unwrap();

    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.status, TaskStatus::Running);
    assert_eq!(loaded.labels, vec!["review"]);
}

#[test]
fn artifact_store_label_updates_do_not_roll_back_runtime_metadata_writes() {
    let (_temp, target) = temp_utf8_dir();
    let mut runtime_metadata =
        TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &runtime_metadata).unwrap();

    let label_store = store.clone();
    let (label_started_tx, label_started_rx) = mpsc::channel();
    let (release_label_tx, release_label_rx) = mpsc::channel();
    let label_thread = thread::spawn(move || {
        label_store
            .update_labels(|labels| {
                labels.push("review".to_owned());
                label_started_tx.send(()).unwrap();
                release_label_rx.recv().unwrap();
                Ok(())
            })
            .unwrap();
    });

    label_started_rx.recv().unwrap();

    let runtime_store = store.clone();
    let (runtime_done_tx, runtime_done_rx) = mpsc::channel();
    runtime_metadata.set_status(TaskStatus::Running);
    let runtime_thread = thread::spawn(move || {
        runtime_store
            .write_runtime_metadata_preserving_user_fields(&mut runtime_metadata)
            .unwrap();
        runtime_done_tx.send(()).unwrap();
    });

    assert!(
        runtime_done_rx
            .recv_timeout(Duration::from_millis(50))
            .is_err()
    );
    release_label_tx.send(()).unwrap();
    label_thread.join().unwrap();
    runtime_thread.join().unwrap();
    runtime_done_rx.recv().unwrap();

    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.status, TaskStatus::Running);
    assert_eq!(loaded.labels, vec!["review"]);
}

#[test]
fn patch_artifacts_write_step_and_final_patch_together() {
    let (_temp, store) = temp_store();

    let patch = "diff --git a/a b/a\n";
    let write_both = || {
        let relative = store
            .write_patch_artifacts("plan", patch.as_bytes())
            .unwrap();
        assert_eq!(relative.as_deref(), Some("01-plan/patch.patch"));
        assert_eq!(fs::read_to_string(store.patch_path("plan")).unwrap(), patch);
        assert_eq!(fs::read_to_string(store.final_patch_path()).unwrap(), patch);
    };

    for empty in ["   \n", " \n"] {
        write_both();
        assert_eq!(
            store
                .write_patch_artifacts("plan", empty.as_bytes())
                .unwrap(),
            None
        );
        assert!(!store.patch_path("plan").exists());
        assert!(!store.final_patch_path().exists());
    }

    write_both();
    assert_eq!(store.write_final_patch(b" \n").unwrap(), None);
    assert_eq!(fs::read_to_string(store.patch_path("plan")).unwrap(), patch);
    assert!(!store.final_patch_path().exists());
}

#[test]
fn step_patch_fault_before_persist_preserves_old_step_and_final_patch() {
    let (_temp, store) = temp_store();
    let old_patch = "diff --git a/old b/old\n";
    let new_patch = "diff --git a/new b/new\n";
    store
        .write_patch_artifacts("plan", old_patch.as_bytes())
        .unwrap();

    let step_path = store.patch_path("plan");
    let final_path = store.final_patch_path();
    let _fault = set_before_persist_fault_hook({
        let step_path = step_path.clone();
        move |path| {
            if path == step_path.as_std_path() {
                bail!("injected step patch persist failure");
            }
            Ok(())
        }
    });

    let error = store
        .write_patch_artifacts("plan", new_patch.as_bytes())
        .unwrap_err()
        .to_string();

    assert!(error.contains("injected step patch persist failure"));
    assert_eq!(fs::read_to_string(step_path).unwrap(), old_patch);
    assert_eq!(fs::read_to_string(final_path).unwrap(), old_patch);
}

#[test]
fn final_patch_fault_preserves_old_final_patch_after_new_step_patch() {
    let (_temp, store) = temp_store();
    let old_patch = "diff --git a/old b/old\n";
    let new_patch = "diff --git a/new b/new\n";
    store
        .write_patch_artifacts("plan", old_patch.as_bytes())
        .unwrap();

    let step_path = store.patch_path("plan");
    let final_path = store.final_patch_path();
    let _fault = set_before_persist_fault_hook({
        let final_path = final_path.clone();
        move |path| {
            if path == final_path.as_std_path() {
                bail!("injected final patch persist failure");
            }
            Ok(())
        }
    });

    let error = store
        .write_patch_artifacts("plan", new_patch.as_bytes())
        .unwrap_err()
        .to_string();

    assert!(error.contains("injected final patch persist failure"));
    assert_eq!(fs::read_to_string(step_path).unwrap(), new_patch);
    assert_eq!(fs::read_to_string(final_path).unwrap(), old_patch);
}

#[test]
fn parent_subtask_patch_copy_fault_preserves_parent_patch_and_propagates() {
    let (_temp, target) = temp_utf8_dir();
    let mut child = TaskMetadata::new("child", target.clone(), None, TaskKind::Workflow, 1);
    let mut parent = TaskMetadata::new(
        "__subtask_group",
        target.clone(),
        None,
        TaskKind::SubtaskGroup {
            title: "parent".to_owned(),
        },
        1,
    );
    parent.subtasks = Some(TaskSubtasks {
        workflow: None,
        parallel: false,
        children: vec![TaskSubtaskRef {
            task_id: child.id,
            index: 1,
            title: "child".to_owned(),
        }],
    });
    let parent_store = ArtifactStore::create(&target, &parent).unwrap();
    let old_parent_patch = "diff --git a/parent b/parent\n";
    parent_store
        .write_final_patch(old_parent_patch.as_bytes())
        .unwrap();

    child.parent_subtask = Some(TaskParentSubtask {
        workflow: None,
        parent_task_id: parent.id,
        index: 1,
        total: 1,
        title: "child".to_owned(),
        previous_sibling_id: None,
    });
    let child_store = ArtifactStore::create(&target, &child).unwrap();
    child_store
        .write_final_patch(b"diff --git a/child b/child\n")
        .unwrap();

    let parent_final_path = parent_store.final_patch_path();
    let lock_path = forgra_root(&target)
        .join(METADATA_LOCKS_DIR)
        .join(format!("{}.lock", parent.id));
    let _fault = set_before_persist_fault_hook({
        let parent_final_path = parent_final_path.clone();
        move |path| {
            if path == parent_final_path.as_std_path() {
                let lock = OpenOptions::new().read(true).write(true).open(&lock_path)?;
                assert!(matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
                bail!("injected parent patch copy failure");
            }
            Ok(())
        }
    });

    let error = child_store
        .set_task_status(&mut child, TaskStatus::Completed)
        .unwrap_err();
    let error = format!("{error:#}");

    assert!(
        error.contains("injected parent patch copy failure"),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(parent_final_path).unwrap(),
        old_parent_patch
    );
}

#[test]
fn completed_subtask_without_patch_clears_parent_aggregate_patch() {
    let (_temp, target) = crate::test_support::temp_git_repo();
    let mut first = TaskMetadata::new("child", target.clone(), None, TaskKind::Workflow, 1);
    let mut second = TaskMetadata::new("child", target.clone(), None, TaskKind::Workflow, 1);
    let mut parent = TaskMetadata::new(
        "__subtask_group",
        target.clone(),
        None,
        TaskKind::SubtaskGroup {
            title: "parent".to_owned(),
        },
        1,
    );
    parent.subtasks = Some(TaskSubtasks {
        workflow: None,
        parallel: false,
        children: vec![
            TaskSubtaskRef {
                task_id: first.id,
                index: 1,
                title: "first".to_owned(),
            },
            TaskSubtaskRef {
                task_id: second.id,
                index: 2,
                title: "second".to_owned(),
            },
        ],
    });
    parent.set_status(TaskStatus::Queued);
    let parent_store = ArtifactStore::create(&target, &parent).unwrap();

    first.parent_subtask = Some(TaskParentSubtask {
        workflow: None,
        parent_task_id: parent.id,
        index: 1,
        total: 2,
        title: "first".to_owned(),
        previous_sibling_id: None,
    });
    second.parent_subtask = Some(TaskParentSubtask {
        workflow: None,
        parent_task_id: parent.id,
        index: 2,
        total: 2,
        title: "second".to_owned(),
        previous_sibling_id: Some(first.id),
    });
    let first_store = ArtifactStore::create(&target, &first).unwrap();
    let second_store = ArtifactStore::create(&target, &second).unwrap();

    let first_patch = "diff --git a/README.md b/README.md\n";
    first_store
        .write_final_patch(first_patch.as_bytes())
        .unwrap();
    first_store
        .set_task_status(&mut first, TaskStatus::Completed)
        .unwrap();
    assert_eq!(
        fs::read_to_string(parent_store.final_patch_path()).unwrap(),
        first_patch
    );

    assert!(!second_store.final_patch_path().exists());
    let start = Barrier::new(3);
    thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            first_store.sync_parent_subtask(&first).unwrap();
        });
        scope.spawn(|| {
            start.wait();
            second_store
                .set_task_status(&mut second, TaskStatus::Completed)
                .unwrap();
        });
        start.wait();
        parent_store.set_favorite(true).unwrap();
    });
    let synced = parent_store.read_metadata().unwrap();
    assert!(synced.favorite);
    assert_eq!(synced.status, TaskStatus::Completed);
    assert!(!parent_store.final_patch_path().exists());

    // An explicitly verified empty child contributes nothing to the aggregate.
    for child in [&mut second, &mut first] {
        let mut step = read_only_plan_step();
        step.id = "implement".into();
        child.steps.push(StepTaskMetadata::pending(&step));
        let sequence =
            child.record_step_execution_start("implement", 1, time::OffsetDateTime::now_utc());
        child.step_mut("implement").unwrap().retry_state.no_change = Some(NoChange {
            sequence,
            head: "saved".into(),
            awaiting_approval: false,
        });
        let store = ArtifactStore::open(&target, child.id).unwrap();
        store.replace_metadata(child).unwrap();
        store.sync_parent_subtask(child).unwrap();
        if child.parent_subtask.as_ref().unwrap().index == 2 {
            assert_eq!(
                fs::read_to_string(parent_store.final_patch_path()).unwrap(),
                first_patch
            );
        }
    }
    assert!(!parent_store.final_patch_path().exists());

    for removed in ["opencode", "claude"] {
        let mut saved = serde_json::to_value(&first).unwrap();
        saved["runtime_options"] = serde_json::to_value(TaskOptions::default()).unwrap();
        saved["runtime_options"]["step_harness_overrides"]["plan"] =
            serde_json::json!({"harness": removed});
        write_json(first_store.metadata_path(), &saved).unwrap();
        let original = fs::read(first_store.metadata_path()).unwrap();
        assert!(
            second_store
                .set_task_status(&mut second, TaskStatus::Completed)
                .is_err()
        );

        assert_eq!(fs::read(first_store.metadata_path()).unwrap(), original);
        assert!(!parent_store.final_patch_path().exists());
        assert_eq!(
            parent_store.read_metadata().unwrap().status,
            TaskStatus::Completed
        );
    }
}

#[test]
fn historical_retry_notes_require_structured_evidence() -> Result<()> {
    let (_temp, target) = temp_utf8_dir();
    let mut m = TaskMetadata::new(
        "plan_implement_review",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    let mut step = read_only_plan_step();
    step.id = "implement".into();
    m.steps.push(StepTaskMetadata::pending(&step));
    m.record_step_execution_start("implement", 1, time::OffsetDateTime::now_utc());
    let store = ArtifactStore::create(&target, &m)?;
    store.append_failure_retry("implement", "private", "secret", true)?;
    m.record_step_execution_start("implement", 2, time::OffsetDateTime::now_utc());
    m.record_step_execution_start("implement", 3, time::OffsetDateTime::now_utc());
    store.replace_metadata(&m)?;
    let cached =
        read_execution_task_metadata_or_quarantine(&store.metadata_path(), "test").unwrap();
    assert_eq!(
        cached.step_executions[1].retry_cause,
        Some(RetryCause::Automatic)
    );
    assert_eq!(cached.step_executions[2].retry_cause, None);
    assert!(
        store
            .read_metadata()?
            .step_executions
            .iter()
            .all(|e| e.retry_cause.is_none())
    );
    Ok(())
}

#[test]
fn retry_execution_folders_are_flat_and_earlier_executions_are_immutable() {
    let (_temp, target) = temp_utf8_dir();
    let step = read_only_plan_step();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    store.write_prompt("plan", "current prompt").unwrap();
    store
        .write_artifact(
            "plan",
            &json!({"passed": true, "summary": "ok"}),
            &step.output_schema,
        )
        .unwrap();
    store
        .write_patch_artifacts("plan", b"diff --git a/a b/a\n")
        .unwrap();
    store
        .write_logs("plan", "stdout from attempt\n", "  \n")
        .unwrap();
    store
        .write_step_auxiliary_text_artifact("plan", "diagnostics.log", "diagnostic\n")
        .unwrap();
    store
        .append_attempt_transcript_segment(
            "plan",
            1,
            TranscriptStreamKind::Stdout,
            "transcript stdout\n",
        )
        .unwrap();
    store
        .write_question("plan", &json!({"prompt": "retry?"}))
        .unwrap();
    let first = store.latest_execution("plan").unwrap();
    assert_eq!(first.record().execution_dir, "01-plan");
    assert_eq!(
        fs::read_to_string(first.prompt_path()).unwrap(),
        "current prompt"
    );
    assert!(!first.stderr_path().exists());
    fs::write(first.root().join("revision-0001.json"), "{}\n").unwrap();

    metadata = store.read_metadata().unwrap();
    let first_step = metadata.step("plan").unwrap();
    assert_eq!(first_step.artifact.as_deref(), Some("01-plan/output.json"));
    assert_eq!(first_step.patch.as_deref(), Some("01-plan/patch.patch"));
    assert_eq!(
        first_step.pending_question.as_deref(),
        Some("01-plan/question-0001.json")
    );
    metadata.step_mut("plan").unwrap().reset_for_retry();
    store.replace_metadata(&metadata).unwrap();

    let reset_metadata = store.read_metadata().unwrap();
    let reset_step = reset_metadata.step("plan").unwrap();
    assert!(reset_step.artifact.is_none());
    assert!(reset_step.patch.is_none());
    assert!(reset_step.pending_question.is_none());
    assert_eq!(reset_metadata.step_executions.len(), 1);
    assert_eq!(
        read_json::<Value>(first.output_path(StepArtifactFormat::Json)).unwrap(),
        json!({"passed": true, "summary": "ok"})
    );
    assert_eq!(
        fs::read_to_string(first.patch_path()).unwrap(),
        "diff --git a/a b/a\n"
    );
    assert_eq!(
        fs::read_to_string(first.stdout_path()).unwrap(),
        "stdout from attempt\n"
    );
    assert!(
        fs::read_to_string(first.transcript_path())
            .unwrap()
            .contains("transcript stdout")
    );
    assert_eq!(
        fs::read_to_string(first.root().join("diagnostics.log")).unwrap(),
        "diagnostic\n"
    );
    assert!(first.root().join("question-0001.json").exists());

    metadata = reset_metadata;
    metadata.step_mut("plan").unwrap().attempts = 2;
    metadata.record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
    store.replace_metadata(&metadata).unwrap();
    store.write_prompt("plan", "retry prompt").unwrap();

    assert_eq!(
        fs::read_to_string(store.root().join("01-plan/prompt.md")).unwrap(),
        "current prompt"
    );
    assert_eq!(
        fs::read_to_string(store.root().join("02-plan/prompt.md")).unwrap(),
        "retry prompt"
    );
    assert_eq!(
        store.plan_revision_path(1),
        store.root().join("01-plan/revision-0001.json")
    );
    assert!(!store.root().join("artifacts").exists());
}
