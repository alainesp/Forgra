use std::{
    sync::{Arc, Barrier, mpsc},
    thread,
    time::Duration,
};

use anyhow::bail;
use serde_json::{Value, json};
use tempfile::tempdir;

use crate::artifacts::paths::{ATTACHMENTS_DIR, FINAL_PATCH_FILE};
use crate::artifacts::persistence::set_before_persist_fault_hook;
use crate::workflows::types::{GateResult, Step};

use super::*;

fn temp_target() -> (tempfile::TempDir, Utf8PathBuf) {
    let temp = tempdir().unwrap();
    let target = utf8_path_buf(temp.path().to_path_buf(), "test temp directory").unwrap();
    (temp, target)
}

#[test]
fn pending_task_root_is_lazy_and_failed_first_write_removes_empty_execution_parent() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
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
    assert!(store.write_markdown_artifact("plan", "# Plan").is_err());
    assert!(!execution_dir.exists());

    fs::create_dir_all(&execution_dir).unwrap();
    fs::write(execution_dir.join("sentinel.txt"), "keep").unwrap();
    assert!(store.write_markdown_artifact("plan", "# Plan").is_err());
    assert!(execution_dir.join("sentinel.txt").exists());
}

#[test]
fn artifact_store_treats_unmarked_task_directory_as_unknown_without_modifying_it() {
    let temp = tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let metadata = TaskMetadata::new("legacy", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut value = serde_json::to_value(&metadata).unwrap();
    value.as_object_mut().unwrap().remove("storage_layout");
    write_json(store.metadata_path(), &value).unwrap();

    let error = ArtifactStore::open(&root, metadata.id).unwrap_err();
    assert!(format!("{error:#}").contains("execution-v1"));
    assert!(store.root().exists());
    assert!(!store.root().join(".corrupt").exists());
}

#[test]
fn metadata_edits_preserve_historical_check_batches() {
    let (_temp, target) = temp_target();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let started_at = OffsetDateTime::now_utc();
    metadata.record_step_execution_start("checks", 1, started_at);
    metadata.record_step_execution_start("checks", 2, started_at);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let mut saved: Value = read_json(store.metadata_path()).unwrap();
    let batches = json!([{
        "slot_wait_ms": 42, "execution_ms": 108,
        "commands": [{"command": ["cargo", "test"], "started_at": started_at, "duration_ms": 96}]
    }]);
    saved["step_executions"][0]["check_batches"] = batches.clone();
    write_json(store.metadata_path(), &saved).unwrap();

    store.set_favorite(true).unwrap();
    let rewritten: Value = read_json(store.metadata_path()).unwrap();
    assert_eq!(rewritten["step_executions"][0]["check_batches"], batches);
    assert!(
        rewritten["step_executions"][1]
            .get("check_batches")
            .is_none()
    );
}

#[test]
fn artifact_store_writes_metadata_and_artifacts() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    assert!(store.root().as_str().contains(FORGRA_DIR));
    assert!(store.root().as_str().contains("tasks"));
    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.id, metadata.id);

    let schema = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap()
    .output_schema;

    store
        .write_artifact("plan", &json!({"passed":true,"summary":"ok"}), &schema)
        .unwrap();
    assert!(store.artifact_path("plan").exists());
    assert_eq!(
        store
            .artifact_path_with_format("plan", StepArtifactFormat::Json)
            .file_name(),
        Some("output.json")
    );

    let transcript_rel = store
        .append_step_transcript_artifact("implement", 1, "stdout\n", "stderr\n")
        .unwrap();
    assert_eq!(transcript_rel, "02-implement/transcript.md");
    let transcript = fs::read_to_string(store.transcript_artifact_path("implement")).unwrap();
    assert!(transcript.contains("# implement Transcript"));
    assert!(transcript.contains("## Attempt 1"));
    assert!(transcript.contains("stdout"));
    assert!(transcript.contains("stderr"));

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
fn artifact_store_reads_empty_harness_invocation_audits_as_empty() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store.acquire_execution_for_write("git", Some(1)).unwrap();
    let path = store.harness_invocations_path("git");

    assert_eq!(store.read_harness_invocations("git").unwrap(), Vec::new());

    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "").unwrap();
    assert_eq!(store.read_harness_invocations("git").unwrap(), Vec::new());

    fs::write(&path, " \n\t ").unwrap();
    assert_eq!(store.read_harness_invocations("git").unwrap(), Vec::new());

    fs::write(&path, "{not valid json").unwrap();
    assert!(store.read_harness_invocations("git").is_err());
}

#[test]
fn lookup_only_path_getter_panics_without_recording_an_execution() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let before = store.read_metadata().unwrap().step_executions;

    assert!(std::panic::catch_unwind(|| store.artifact_path("plan")).is_err());

    let after = store.read_metadata().unwrap().step_executions;
    assert_eq!(after, before);
    assert!(after.is_empty());
}

#[test]
fn attempt_transcript_preserves_adjacent_stream_chunks() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();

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
fn attempt_transcript_coalesces_adjacent_agent_and_tool_output_events() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    store
        .append_attempt_transcript_event("implement", 1, &TranscriptEvent::agent("hello"))
        .unwrap();
    store
        .append_attempt_transcript_event("implement", 1, &TranscriptEvent::agent(" world"))
        .unwrap();

    let source =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert_eq!(source.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 1);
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
    assert_eq!(source.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 1);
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
    assert_eq!(source.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 1);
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
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();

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
        "<!-- forgra:transcript-v2 not-hex -->\nlegacy tail\n",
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
    assert_eq!(malformed.matches(TRANSCRIPT_V2_MARKER_PREFIX).count(), 1);
    assert_eq!(malformed.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 1);
}

#[test]
fn attempt_transcript_preserves_decodable_ambiguous_legacy_tail_when_appending() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .acquire_execution_for_write("implement", Some(1))
        .unwrap();
    let path = store.attempt_transcript_artifact_path("implement", 1);
    ensure_parent_dir(path.as_std_path()).unwrap();

    let legacy_event = TranscriptEvent::agent("uncertain\n");
    let metadata_hex = serde_json::to_vec(&legacy_event.metadata())
        .unwrap()
        .into_iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let original = format!(
        "{TRANSCRIPT_V2_MARKER_PREFIX}{metadata_hex} -->\n{}{}\n",
        legacy_event.body(),
        TRANSCRIPT_END_MARKER,
    );
    fs::write(&path, &original).unwrap();

    store
        .append_attempt_transcript_event("implement", 1, &TranscriptEvent::agent("tail"))
        .unwrap();

    let source = fs::read_to_string(path).unwrap();
    assert!(source.starts_with(&original));
    assert_eq!(source.matches(TRANSCRIPT_V2_MARKER_PREFIX).count(), 1);
    assert_eq!(source.matches(TRANSCRIPT_V3_MARKER_PREFIX).count(), 1);
    assert_eq!(
        decode_transcript_events(&source).unwrap(),
        Some(vec![
            TranscriptEvent::agent("uncertain"),
            TranscriptEvent::agent("tail")
        ])
    );
}

#[test]
fn reopened_legacy_task_store_continues_writing_only_v2_records() {
    let (_temp, target) = temp_target();
    let mut metadata = TaskMetadata::new("legacy", target.clone(), None, TaskKind::Workflow, 1);
    metadata.transcript_format = TaskTranscriptFormat::LegacyV2;
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .append_attempt_transcript_event("implement", 1, &TranscriptEvent::agent("first"))
        .unwrap();
    drop(store);

    let reopened = ArtifactStore::open(&target, metadata.id).unwrap();
    reopened
        .append_attempt_transcript_event("implement", 2, &TranscriptEvent::agent("second"))
        .unwrap();

    for attempt in [1, 2] {
        let source =
            fs::read_to_string(reopened.attempt_transcript_artifact_path("implement", attempt))
                .unwrap();
        assert!(source.contains(TRANSCRIPT_V2_MARKER_PREFIX));
        assert!(!source.contains(TRANSCRIPT_V3_MARKER_PREFIX));
        assert!(!source.contains(if attempt == 1 { "first" } else { "second" }));
        assert!(decode_transcript_events(&source).unwrap().is_some());
    }
}

#[test]
fn artifact_store_covers_runtime_files() {
    let (_temp, target) = temp_target();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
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
    store.remove_question("plan").unwrap();
    assert!(!store.question_path("plan").exists());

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
    let (_temp, target) = temp_target();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store.write_logs("plan", "stdout", "stderr").unwrap();
    fs::remove_file(store.metadata_path()).unwrap();

    assert!(store.read_logs("plan").is_err());
    assert!(store.read_log_tails("plan").is_err());
}

#[test]
fn artifact_store_covers_numbered_records() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    store.append_history_event("event", "", None).unwrap();
    assert!(!store.root().join("history").exists());
    store.append_history_event("event", "one\n", None).unwrap();
    store
        .append_history_event("event", "two\n", Some("plan"))
        .unwrap();

    let first_path = store.root().join("history/event-0001.json");
    let second_path = store.root().join("history/event-0002.json");
    let first_json = read_json::<Value>(&first_path).unwrap();
    assert_eq!(first_json.as_object().unwrap().len(), 3);
    assert!(first_json.get("timestamp").is_some());
    assert_eq!(first_json["kind"], "event");
    assert_eq!(first_json["message"], "one\n");
    assert!(first_json.get("related_step_id").is_none());
    assert!(first_json.get("related_task_id").is_none());
    assert!(first_json.get("related_execution").is_none());

    let second_json = read_json::<Value>(&second_path).unwrap();
    assert_eq!(second_json.as_object().unwrap().len(), 4);
    assert!(second_json.get("timestamp").is_some());
    assert_eq!(second_json["kind"], "event");
    assert_eq!(second_json["message"], "two\n");
    assert_eq!(second_json["related_step_id"], "plan");
    assert!(second_json.get("related_task_id").is_none());
    assert!(second_json.get("related_execution").is_none());

    let first_event = read_json::<TaskHistoryEvent>(&first_path).unwrap();
    assert_eq!(first_event.message, "one\n");
    assert!(first_event.related_step_id.is_none());
    let second_event = read_json::<TaskHistoryEvent>(&second_path).unwrap();
    assert_eq!(second_event.message, "two\n");
    assert_eq!(second_event.related_step_id.as_deref(), Some("plan"));

    store.write_markdown_artifact("plan", "# Plan v1").unwrap();
    let first = store
        .append_plan_revision("plan", "approve_plan", "needs work")
        .unwrap();
    assert_eq!(first.index, 1);
    store.write_markdown_artifact("plan", "# Plan v2").unwrap();
    let second = store
        .append_plan_revision("plan", "approve_plan", "still needs work")
        .unwrap();
    assert_eq!(second.index, 2);
    assert_eq!(
        store.latest_plan_revision("plan").unwrap().unwrap().index,
        2
    );
    assert!(store.latest_plan_revision("other").unwrap().is_none());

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

    store
        .acquire_execution_for_write("checks", Some(1))
        .unwrap();
    write_json(
        store.artifact_path("checks"),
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
    let check_rework = store
        .append_check_rework("checks", "implement", "fix checks", true)
        .unwrap();
    assert_eq!(check_rework.index, 1);
    assert!(check_rework.automatic);
    assert_eq!(check_rework.checks["commands"][0]["stderr"], "err");
    assert_eq!(
        store
            .latest_check_rework("implement")
            .unwrap()
            .unwrap()
            .index,
        1
    );
    assert_eq!(store.check_reworks_for_step("checks").unwrap().len(), 1);
    assert!(store.check_reworks_for_step("other").unwrap().is_empty());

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
    assert_eq!(
        store
            .latest_step_retry_feedback("implement")
            .unwrap()
            .unwrap()
            .index,
        1
    );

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
}

#[test]
fn artifact_store_covers_patch_lookup() {
    let (_temp, target) = temp_target();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    let patch_rel = store
        .write_patch_artifacts("plan", "diff --git a/file b/file\n")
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
    metadata.steps[0].patch = None;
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
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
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
            .write_execution_patch_file("plan", "manual.patch", "diff --git a/a b/a\n")
            .unwrap()
            .as_deref(),
        Some("01-plan/manual.patch")
    );
    assert!(
        store
            .write_execution_patch_file("plan", "nested/manual.patch", "diff --git a/a b/a\n")
            .unwrap_err()
            .to_string()
            .contains("path separators")
    );
}

#[test]
fn step_user_answer_appends_are_concurrency_safe() {
    const APPEND_COUNT: usize = 32;

    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = Arc::new(ArtifactStore::create(&target, &metadata).unwrap());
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
    let (_temp, target) = temp_target();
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
        "final",
    ] {
        let prompt_error = store
            .write_prompt(step_id, "prompt")
            .unwrap_err()
            .to_string();
        assert!(
            prompt_error.contains("step id"),
            "{step_id:?}: {prompt_error}"
        );

        let artifact_error = store
            .write_artifact(step_id, &json!({}), &schema)
            .unwrap_err()
            .to_string();
        assert!(
            artifact_error.contains("step id"),
            "{step_id:?}: {artifact_error}"
        );

        let patch_error = store
            .write_patch_artifacts(step_id, "")
            .unwrap_err()
            .to_string();
        assert!(
            patch_error.contains("step id"),
            "{step_id:?}: {patch_error}"
        );
    }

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
    ] {
        let error = store
            .patch_path_for_step(&metadata, step_id)
            .unwrap_err()
            .to_string();
        assert!(error.contains("step id"), "{step_id:?}: {error}");
    }

    store
        .write_final_patch("diff --git a/file b/file\n")
        .unwrap();
    assert_eq!(
        store
            .patch_path_for_step(&metadata, FINAL_PATCH_SELECTOR)
            .unwrap(),
        store.final_patch_path()
    );
}

#[test]
fn corrupt_numbered_history_is_quarantined_and_index_not_reused() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();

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
    let (_temp, target) = temp_target();
    let mut metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let original_updated_at = metadata.updated_at;
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    store
        .set_task_status(&mut metadata, TaskStatus::Completed)
        .unwrap();

    assert_eq!(metadata.status, TaskStatus::Completed);
    assert!(metadata.updated_at >= original_updated_at);
    let loaded = store.read_metadata().unwrap();
    assert_eq!(loaded.status, TaskStatus::Completed);
    assert_eq!(loaded.updated_at, metadata.updated_at);
}

#[test]
fn artifact_store_runtime_metadata_writes_preserve_user_owned_fields() {
    let (_temp, target) = temp_target();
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
fn artifact_store_favorite_updates_do_not_touch_updated_at() {
    let (_temp, target) = temp_target();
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
    let (_temp, target) = temp_target();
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
    let (_temp, target) = temp_target();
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
    let (_temp, target) = temp_target();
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
    let (_temp, target) = temp_target();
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
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    let patch_rel = store
        .write_patch_artifacts("plan", "diff --git a/a b/a\n")
        .unwrap();
    assert_eq!(patch_rel.as_deref(), Some("01-plan/patch.patch"));
    assert!(store.patch_path("plan").exists());
    assert!(store.final_patch_path().exists());

    assert_eq!(store.write_patch_artifacts("plan", "   \n").unwrap(), None);
    assert!(!store.patch_path("plan").exists());
    assert!(!store.final_patch_path().exists());

    let patch_rel = store
        .write_patch_artifacts("plan", "diff --git a/a b/a\n")
        .unwrap();
    assert_eq!(patch_rel.as_deref(), Some("01-plan/patch.patch"));
    assert!(store.patch_path("plan").exists());
    assert!(store.final_patch_path().exists());

    assert_eq!(store.write_patch_artifacts("plan", " \n").unwrap(), None);
    assert!(!store.patch_path("plan").exists());
    assert!(!store.final_patch_path().exists());

    let patch_rel = store
        .write_patch_artifacts("plan", "diff --git a/a b/a\n")
        .unwrap();
    assert_eq!(patch_rel.as_deref(), Some("01-plan/patch.patch"));
    assert!(store.patch_path("plan").exists());
    assert!(store.final_patch_path().exists());

    assert_eq!(store.write_final_patch(" \n").unwrap(), None);
    assert!(store.patch_path("plan").exists());
    assert!(!store.final_patch_path().exists());
}

#[test]
fn step_patch_fault_before_persist_preserves_old_step_and_final_patch() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let old_patch = "diff --git a/old b/old\n";
    let new_patch = "diff --git a/new b/new\n";
    store.write_patch_artifacts("plan", old_patch).unwrap();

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
        .write_patch_artifacts("plan", new_patch)
        .unwrap_err()
        .to_string();

    assert!(error.contains("injected step patch persist failure"));
    assert_eq!(fs::read_to_string(step_path).unwrap(), old_patch);
    assert_eq!(fs::read_to_string(final_path).unwrap(), old_patch);
}

#[test]
fn final_patch_fault_preserves_old_final_patch_after_new_step_patch() {
    let (_temp, target) = temp_target();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let old_patch = "diff --git a/old b/old\n";
    let new_patch = "diff --git a/new b/new\n";
    store.write_patch_artifacts("plan", old_patch).unwrap();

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
        .write_patch_artifacts("plan", new_patch)
        .unwrap_err()
        .to_string();

    assert!(error.contains("injected final patch persist failure"));
    assert_eq!(fs::read_to_string(step_path).unwrap(), new_patch);
    assert_eq!(fs::read_to_string(final_path).unwrap(), old_patch);
}

#[test]
fn parent_subtask_patch_copy_fault_preserves_parent_patch_and_propagates() {
    let (_temp, target) = temp_target();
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
        parallel: false,
        children: vec![TaskSubtaskRef {
            task_id: child.id,
            index: 1,
            title: "child".to_owned(),
        }],
    });
    let parent_store = ArtifactStore::create(&target, &parent).unwrap();
    let old_parent_patch = "diff --git a/parent b/parent\n";
    parent_store.write_final_patch(old_parent_patch).unwrap();

    child.parent_subtask = Some(TaskParentSubtask {
        parent_task_id: parent.id,
        index: 1,
        total: 1,
        title: "child".to_owned(),
        previous_sibling_id: None,
    });
    let child_store = ArtifactStore::create(&target, &child).unwrap();
    child_store
        .write_final_patch("diff --git a/child b/child\n")
        .unwrap();

    let parent_final_path = parent_store.final_patch_path();
    let _fault = set_before_persist_fault_hook({
        let parent_final_path = parent_final_path.clone();
        move |path| {
            if path == parent_final_path.as_std_path() {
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
    let (_temp, target) = temp_target();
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
        parent_task_id: parent.id,
        index: 1,
        total: 2,
        title: "first".to_owned(),
        previous_sibling_id: None,
    });
    second.parent_subtask = Some(TaskParentSubtask {
        parent_task_id: parent.id,
        index: 2,
        total: 2,
        title: "second".to_owned(),
        previous_sibling_id: Some(first.id),
    });
    let first_store = ArtifactStore::create(&target, &first).unwrap();
    let second_store = ArtifactStore::create(&target, &second).unwrap();

    let first_patch = "diff --git a/README.md b/README.md\n";
    first_store.write_final_patch(first_patch).unwrap();
    first_store
        .set_task_status(&mut first, TaskStatus::Completed)
        .unwrap();
    assert_eq!(
        fs::read_to_string(parent_store.final_patch_path()).unwrap(),
        first_patch
    );

    assert!(!second_store.final_patch_path().exists());
    for removed in ["opencode", "claude"] {
        let mut saved = serde_json::to_value(&first).unwrap();
        saved["runtime_options"] = serde_json::to_value(TaskOptions::default()).unwrap();
        saved["runtime_options"]["step_harness_overrides"]["plan"] =
            serde_json::json!({"harness": removed});
        write_json(first_store.metadata_path(), &saved).unwrap();
        let original = fs::read(first_store.metadata_path()).unwrap();
        second_store
            .set_task_status(&mut second, TaskStatus::Completed)
            .unwrap();

        assert_eq!(fs::read(first_store.metadata_path()).unwrap(), original);
        assert!(!parent_store.final_patch_path().exists());
        assert_eq!(
            parent_store.read_metadata().unwrap().status,
            TaskStatus::Completed
        );
    }
}

#[test]
fn retry_execution_folders_are_flat_and_earlier_executions_are_immutable() {
    let (_temp, target) = temp_target();
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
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
        .write_patch_artifacts("plan", "diff --git a/a b/a\n")
        .unwrap();
    store
        .write_logs("plan", "stdout from attempt\n", "  \n")
        .unwrap();
    store
        .write_step_auxiliary_text_artifact("plan", "diagnostics.log", "diagnostic\n")
        .unwrap();
    store
        .append_step_transcript_artifact("plan", 1, "transcript stdout\n", "transcript stderr\n")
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
    assert!(first_step.artifact.is_some());
    assert!(first_step.patch.is_some());
    assert!(first_step.pending_question.is_some());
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
