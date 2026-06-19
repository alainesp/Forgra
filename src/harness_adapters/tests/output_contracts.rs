use super::support::*;

#[test]
fn codex_forwards_the_normalized_schema_unchanged() {
    let schema = crate::structured_output::normalize_schema(json!({
        "type": "object",
        "properties": {
            "changed_files": {
                "type": "array",
                "items": { "type": "string" }
            },
            "details": {
                "type": ["object", "null"],
                "properties": {
                    "summary": { "type": "string" }
                }
            }
        },
        "definitions": {
            "Finding": {
                "type": "object",
                "properties": {
                    "message": { "type": "string" }
                }
            }
        }
    }))
    .unwrap();

    let strict = codex_strict_output_schema(&schema);

    assert_eq!(strict, schema);
}

#[test]
fn parse_harness_json_extracts_codex_agent_message_payload() {
    let stdout = concat!(
        "{\"type\":\"thread.started\",\"thread_id\":\"abc\"}\n",
        "{\"type\":\"agent_message\",\"text\":\"{\\\"changed_files\\\":[\\\"src/lib.rs\\\"],\\\"validation_summary\\\":\\\"ok\\\"}\"}\n",
        "{\"type\":\"turn.completed\"}\n",
    );

    let parsed = parse_harness_json(stdout).unwrap().unwrap();

    assert_eq!(parsed["changed_files"], json!(["src/lib.rs"]));
    assert_eq!(parsed["validation_summary"], "ok");
}

#[test]
fn parse_harness_json_extracts_nested_codex_agent_message_payload() {
    let stdout = concat!(
        "{\"type\":\"item.completed\",\"item\":{\"id\":\"item_1\",\"type\":\"agent_message\",\"text\":\"{\\\"changed_files\\\":[\\\"C:\\\\\\\\repo\\\\\\\\src\\\\\\\\lib.rs\\\"],\\\"patch_artifact\\\":null,\\\"validation_summary\\\":\\\"ok\\\"}\"}}\n",
        "{\"type\":\"turn.completed\"}\n",
    );

    let parsed = parse_harness_json(stdout).unwrap().unwrap();

    assert_eq!(parsed["changed_files"], json!(["C:\\repo\\src\\lib.rs"]));
    assert_eq!(parsed["patch_artifact"], Value::Null);
    assert_eq!(parsed["validation_summary"], "ok");
}

#[test]
fn parse_harness_json_keeps_plain_json_output() {
    let parsed = parse_harness_json("{\"ok\":true}\n").unwrap().unwrap();

    assert_eq!(parsed, json!({"ok": true}));
}

#[test]
fn finish_headless_response_rejects_nonzero_before_output() {
    let mut request = harness_request_for_command_contract(
        Utf8PathBuf::from("."),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    request.harness = HarnessKind::Claude;
    let mut stdout = BoundedByteTail::default();
    stdout.push(br#"{"ok":true}"#);

    let error = finish_headless_response(
        &request,
        portable_pty::ExitStatus::with_exit_code(23),
        stdout,
        Some(HarnessOutput::Json(json!({"ok": true}))),
    )
    .unwrap_err();

    let message = format!("{error:#}");
    assert!(message.contains("harness headless pty exited with status code 23"));
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapter_nonzero_exit_includes_stderr() {
    let shim = HarnessCliShim::new(ShimMode::NonzeroStderr);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;

    let error = execute_adapter(
        &codex,
        HarnessKind::Codex,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();

    let message = format!("{error:#}");
    assert!(message.contains("Codex app-server"));
    assert!(message.contains("fake harness failure on codex"));
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapter_bounds_large_raw_stream_tails_and_keeps_full_logs() {
    let shim = HarnessCliShim::new(ShimMode::LargeJsonNoise);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;
    let stdout_path = cwd.join("large.stdout.log");
    let stderr_path = cwd.join("large.stderr.log");

    let response = claude
        .execute(HarnessRequest {
            harness: HarnessKind::Claude,
            harness_role: None,
            step_id: "large".into(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                stdout_log_path: Some(stdout_path.clone()),
                stderr_log_path: Some(stderr_path.clone()),
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(
            json!({"harness": "claude", "ok": true})
        ))
    );
    assert!(response.stdout.len() <= HARNESS_OUTPUT_TAIL_CAP);
    assert!(response.stderr.len() <= HARNESS_OUTPUT_TAIL_CAP);
    assert!(!response.stdout.contains("leading-noise"));
    assert!(response.stdout.contains("trailing-noise"));

    let stdout_log = fs::read_to_string(stdout_path).unwrap();
    let stderr_log = fs::read_to_string(stderr_path).unwrap();
    assert!(stdout_log.len() > HARNESS_OUTPUT_TAIL_CAP * 2);
    assert!(stdout_log.contains(r#"{"harness":"claude","ok":true}"#));
    assert_eq!(stderr_log.len(), HARNESS_OUTPUT_TAIL_CAP + 8192);
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapter_error_diagnostic_uses_bounded_tail() {
    let shim = HarnessCliShim::new(ShimMode::LargeNonzeroStderr);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;

    let error = execute_adapter(
        &claude,
        HarnessKind::Claude,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();

    let message = format!("{error:#}");
    assert!(message.contains("useful error tail"));
    assert!(!message.contains("stderr-start"));
    assert!(message.len() < 8 * 1024);
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapter_invalid_json_returns_parse_error() {
    let shim = HarnessCliShim::new(ShimMode::InvalidJson);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;

    let error = execute_adapter(
        &claude,
        HarnessKind::Claude,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();

    assert!(format!("{error:#}").contains("harness stdout did not contain valid JSON"));
}

#[tokio::test(flavor = "current_thread")]
async fn native_nonzero_after_json_rejects_artifact() {
    let shim = HarnessCliShim::new(ShimMode::NativeNonzeroAfterJson);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;

    let error = execute_adapter(
        &claude,
        HarnessKind::Claude,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();

    let message = format!("{error:#}");
    assert!(message.contains("harness process exited with status"));
    assert!(message.contains("23"));
    assert!(!message.contains("harness stdout did not contain valid JSON"));
}

#[cfg(not(windows))]
#[tokio::test(flavor = "current_thread")]
async fn headless_pty_nonzero_after_json_rejects_artifact() {
    let shim = HarnessCliShim::new(ShimMode::HeadlessNonzeroAfterJson);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;

    let error = execute_adapter_with_role(
        &claude,
        HarnessKind::Claude,
        Some(HarnessRole::WorkflowReview),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();

    let message = format!("{error:#}");
    assert!(message.contains("harness headless pty exited with status code 23"));
    assert!(!message.contains("output did not contain valid JSON"));
}
