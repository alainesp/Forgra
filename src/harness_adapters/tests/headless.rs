use super::support::*;

#[test]
fn non_codex_image_attachment_prompt_lists_retained_paths() {
    let attachment = HarnessImageAttachment {
        name: "diagram.png".to_owned(),
        path: Utf8PathBuf::from("C:/work/run/attachments/image-01.png"),
        mime_type: "image/png".to_owned(),
        width: 320,
        height: 240,
        size_bytes: 2_048,
    };

    let prompt = prompt_with_image_attachments("Inspect this.".to_owned(), &[attachment]);

    assert!(prompt.contains("Inspect this.\n\nAttached images:"));
    assert!(prompt.contains("diagram.png (320x240, 2.0 KB):"));
    assert!(prompt.contains("C:/work/run/attachments/image-01.png"));
}

#[test]
fn headless_prompt_and_quit_sequence_are_explicit() {
    let prompt = headless_prompt(TEST_PROMPT, &json!({"type": "object"})).unwrap();

    assert!(prompt.contains(TEST_PROMPT));
    assert!(prompt.contains("Respond with exactly one compact JSON object"));
    assert!(prompt.contains(HEADLESS_RESPONSE_MARKER));
    assert_eq!(HEADLESS_QUIT_KEYS, b"/quit\r\x04");
}

#[test]
fn headless_markdown_prompt_and_extractor_use_explicit_markers() {
    let prompt = headless_prompt_for_format(
        TEST_PROMPT,
        &json!({"type": "object"}),
        StepArtifactFormat::Markdown,
    )
    .unwrap();

    assert!(prompt.contains(TEST_PROMPT));
    assert!(prompt.contains(HEADLESS_MARKDOWN_BEGIN_MARKER));
    assert!(prompt.contains(HEADLESS_MARKDOWN_END_MARKER));
    assert!(!prompt.contains("<markdown>"));
    assert_eq!(find_headless_markdown(prompt.as_bytes()), None);

    let echoed_then_output = format!(
        "{prompt}\n\x1b[32mready\x1b[0m\n{HEADLESS_MARKDOWN_BEGIN_MARKER}\n# Plan\n\nDo it.\n{HEADLESS_MARKDOWN_END_MARKER}\n"
    );
    assert_eq!(
        find_headless_markdown(echoed_then_output.as_bytes()).as_deref(),
        Some("# Plan\n\nDo it.")
    );

    let output = format!(
        "\x1b[32mready\x1b[0m\n{HEADLESS_MARKDOWN_BEGIN_MARKER}\n# Plan\n\nDo it.\n{HEADLESS_MARKDOWN_END_MARKER}\n"
    );
    assert_eq!(
        find_headless_markdown(output.as_bytes()).as_deref(),
        Some("# Plan\n\nDo it.")
    );
}

#[test]
fn antigravity_headless_prompt_detection_covers_trust_and_auth() {
    assert_eq!(
        detect_antigravity_headless_prompt(
            "\x1b[33mAccessing workspace:\x1b[0m\nDo you trust the contents of this project?"
        ),
        Some(AntigravityHeadlessPrompt::WorkspaceTrust)
    );
    assert_eq!(
        detect_antigravity_headless_prompt(
            "Welcome to the Antigravity CLI. You are currently not signed in."
        ),
        Some(AntigravityHeadlessPrompt::SignInRequired)
    );
    assert_eq!(detect_antigravity_headless_prompt("ready"), None);
}

#[test]
fn antigravity_trust_prompt_uses_live_answer_dialog() {
    let (_temp, cwd) = temp_utf8_dir();
    let mut request = harness_request_for_command_contract(
        cwd,
        Some(HarnessRole::LegacyTriage),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Markdown,
    );
    request.harness = HarnessKind::Antigravity;
    request.step_id = "ask".to_owned();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let (answer_tx, answer_rx) = std::sync::mpsc::channel();
    answer_tx
        .send(HarnessLiveAnswer {
            selected_index: 0,
            answer: json!("Yes, I trust this folder"),
            notes: None,
        })
        .unwrap();
    request.execution = HarnessExecution {
        event_sender: Some(event_tx),
        live_answer_receiver: Some(Arc::new(Mutex::new(answer_rx))),
        ..HarnessExecution::default()
    };

    let mut state = AntigravityPromptState::default();
    let mut writer = Vec::new();
    let handled = state
        .handle_output(
            &request,
            b"Do you trust the contents of this project?",
            &mut writer,
            None,
        )
        .unwrap();

    assert_eq!(handled, AntigravityPromptAction::Handled);
    assert_eq!(writer, b"\r");
    let event = event_rx.try_recv().unwrap();
    let HarnessStreamEvent::UserQuestion {
        step_id,
        question,
        options,
        kind,
    } = event
    else {
        panic!("expected user question event");
    };
    assert_eq!(step_id, "ask");
    assert!(question.contains("Antigravity CLI is asking whether to trust"));
    assert_eq!(kind, HarnessQuestionKind::AntigravityWorkspaceTrust);
    assert_eq!(options[0].label, "Yes, I trust this folder");
    assert!(options[0].recommended);
    assert_eq!(options[1].label, "No, exit");
}

#[test]
fn antigravity_trust_prompt_without_live_answer_fails_with_guidance() {
    let (_temp, cwd) = temp_utf8_dir();
    let mut request = harness_request_for_command_contract(
        cwd,
        Some(HarnessRole::LegacyTriage),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Markdown,
    );
    request.harness = HarnessKind::Antigravity;
    let mut state = AntigravityPromptState::default();
    let mut writer = Vec::new();

    let error = state
        .handle_output(
            &request,
            b"Do you trust the contents of this project?",
            &mut writer,
            None,
        )
        .unwrap_err();

    assert!(
        format!("{error:#}").contains("not connected to a live answer dialog"),
        "{error:#}"
    );
    assert!(writer.is_empty());
}

#[test]
fn headless_terminal_query_handler_answers_standalone_cursor_query() {
    let (visible, responses) = handle_terminal_query_chunks(&[&b"\x1b[6n"[..]]);

    assert!(visible.is_empty());
    assert_eq!(responses, b"\x1b[1;1R");
}

#[test]
fn headless_terminal_query_handler_strips_embedded_cursor_query() {
    let (visible, responses) = handle_terminal_query_chunks(&[&b"before \x1b[6nafter"[..]]);

    assert_eq!(visible, b"before after");
    assert_eq!(responses, b"\x1b[1;1R");
}

#[test]
fn headless_terminal_query_handler_answers_repeated_cursor_queries() {
    let (visible, responses) = handle_terminal_query_chunks(&[&b"\x1b[6n\x1b[6ntext"[..]]);

    assert_eq!(visible, b"text");
    assert_eq!(responses, b"\x1b[1;1R\x1b[1;1R");
}

#[test]
fn headless_terminal_query_handler_answers_split_cursor_query() {
    let (visible, responses) =
        handle_terminal_query_chunks(&[&b"before \x1b["[..], &b"6"[..], &b"nafter"[..]]);

    assert_eq!(visible, b"before after");
    assert_eq!(responses, b"\x1b[1;1R");
}

#[test]
fn headless_terminal_query_handler_preserves_false_prefix() {
    let (visible, responses) = handle_terminal_query_chunks(&[&b"before \x1b[6xafter"[..]]);

    assert_eq!(visible, b"before \x1b[6xafter");
    assert!(responses.is_empty());
}

#[test]
fn plain_text_normalizer_strips_osc_bel_title_sequence() {
    let normalized = normalize_plain_text("\x1b]0;C:\\Program Files\\nodejs\\node.exe\x07Ready\n");

    assert_eq!(normalized, "Ready\n");
}

#[test]
fn plain_text_normalizer_strips_osc_st_title_sequence() {
    let normalized = normalize_plain_text("\x1b]0;Forgra\x1b\\Ready\n");

    assert_eq!(normalized, "Ready\n");
}

#[test]
fn plain_text_normalizer_preserves_caret_escaped_csi_cursor_motion() {
    let normalized = normalize_plain_text("first^[[2K^[[1Esecond");

    assert_eq!(normalized, "first\nsecond");
}

#[test]
fn plain_text_normalizer_strips_dcs_st_sequence() {
    let normalized = normalize_plain_text("before\x1bPpayload\x1b\\after");

    assert_eq!(normalized, "beforeafter");
}

#[test]
fn headless_terminal_replay_compacts_cursor_redraw_noise() {
    let text = replay_headless_terminal_text(
        HarnessTerminalSize { rows: 4, cols: 40 },
        b"Ready\nspinki\rDone\x1b[K\n",
    );

    assert!(text.contains("Ready"));
    assert!(text.contains("Done"));
    assert!(!text.contains("spinki"));
    assert!(!text.contains('\x1b'));
}

#[test]
fn headless_pty_streams_raw_transcript_chunks_without_touching_stdout_log() {
    let (_temp, cwd) = temp_utf8_dir();
    let stdout_path = cwd.join("stdout.log");
    let transcript_path = cwd.join("transcript.log");
    let request = HarnessRequest {
        harness: HarnessKind::Codex,
        harness_role: Some(HarnessRole::WorkflowReview),
        step_id: "review".into(),
        skill: None,
        skill_source: None,
        prompt: TEST_PROMPT.into(),
        image_attachments: Vec::new(),
        cwd: cwd.clone(),
        output_schema: json!({}),
        output_format: StepArtifactFormat::Json,
        timeout: Duration::from_secs(1),
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: HarnessOptions::default(),
        execution: HarnessExecution {
            stdout_log_path: Some(stdout_path.clone()),
            transcript_log_path: Some(transcript_path.clone()),
            ..HarnessExecution::default()
        },
    };

    emit_headless_chunk(&request, b"\x1b]0;C:\\Program Files\\nodejs\\node.exe").unwrap();
    emit_headless_chunk(&request, b"\x07Ready\nspinki\rDone\x1b[K\n").unwrap();

    let raw_stdout = fs::read_to_string(stdout_path).unwrap();
    assert!(raw_stdout.contains("0;C:\\Program Files\\nodejs\\node.exe"));
    let raw = b"\x1b]0;C:\\Program Files\\nodejs\\node.exe\x07Ready\nspinki\rDone\x1b[K\n";

    let transcript = fs::read_to_string(transcript_path).unwrap();
    assert_eq!(transcript.as_bytes(), raw);
    assert!(transcript.contains("Ready"));
    assert!(transcript.contains("Done"));
    assert!(transcript.contains("0;"));
    assert!(transcript.contains("node.exe"));
    assert!(transcript.contains("spinki"));
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapter_timeout_returns_timeout_error() {
    let shim = HarnessCliShim::new(ShimMode::SleepForTimeout);
    let cwd = workdir(&shim);
    let open_code = OpenCodeAdapter;

    let error = execute_adapter_with_role(
        &open_code,
        HarnessKind::OpenCode,
        Some(HarnessRole::Git),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(1),
    )
    .await
    .unwrap_err();

    assert!(format!("{error:#}").contains("harness process timed out after 1s"));
}

#[cfg(windows)]
#[tokio::test(flavor = "current_thread")]
async fn native_timeout_kills_descendant_holding_stdout() {
    let shim = HarnessCliShim::new(ShimMode::NativeHeldStdoutTimeout);
    let cwd = workdir(&shim);
    let marker = cwd.join("held-stdout-marker.txt");
    shim.set_held_stdout_marker(marker.as_std_path());
    let open_code = OpenCodeAdapter;

    let error = tokio::time::timeout(
        Duration::from_secs(5),
        execute_adapter_with_role(
            &open_code,
            HarnessKind::OpenCode,
            Some(HarnessRole::Git),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::from_secs(1),
        ),
    )
    .await
    .expect("timeout handling should return before outer timeout")
    .unwrap_err();

    assert!(format!("{error:#}").contains("harness process timed out after 1s"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!marker.exists(), "held stdout descendant survived timeout");
}

#[cfg(windows)]
#[tokio::test(flavor = "current_thread")]
async fn native_cancellation_kills_descendant_holding_stdout() {
    let shim = HarnessCliShim::new(ShimMode::NativeHeldStdoutTimeout);
    let cwd = workdir(&shim);
    let marker = cwd.join("held-stdout-cancel-marker.txt");
    shim.set_held_stdout_marker(marker.as_std_path());
    let open_code = OpenCodeAdapter;
    let cancellation_token = CancellationToken::new();
    let request = HarnessRequest {
        harness: HarnessKind::OpenCode,
        harness_role: Some(HarnessRole::Git),
        step_id: "opencode".into(),
        skill: None,
        skill_source: None,
        prompt: TEST_PROMPT.into(),
        image_attachments: Vec::new(),
        cwd: cwd.clone(),
        output_schema: json!({}),
        output_format: StepArtifactFormat::Json,
        timeout: Duration::ZERO,
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: HarnessOptions::default(),
        execution: HarnessExecution {
            cancellation_token: cancellation_token.clone(),
            ..HarnessExecution::default()
        },
    };
    let response = open_code.execute(request);
    tokio::pin!(response);

    tokio::select! {
        _ = &mut response => panic!("harness returned before cancellation"),
        _ = tokio::time::sleep(Duration::from_millis(200)) => {
            cancellation_token.cancel();
        }
    }

    let error = tokio::time::timeout(Duration::from_secs(5), &mut response)
        .await
        .expect("cancellation should return before outer timeout")
        .unwrap_err();

    assert!(format!("{error:#}").contains("aborted by user"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !marker.exists(),
        "held stdout descendant survived cancellation"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapter_zero_timeout_allows_process_completion() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;

    let response = tokio::time::timeout(
        Duration::from_secs(2),
        execute_adapter(
            &claude,
            HarnessKind::Claude,
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::ZERO,
        ),
    )
    .await
    .expect("zero timeout should not hang")
    .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(
            json!({"harness": "claude", "ok": true})
        ))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_backend_idle_recovery_restarts_with_continuation_prompt() {
    let shim = HarnessCliShim::new(ShimMode::NativeIdleThenSuccess);
    let cwd = workdir(&shim);
    let open_code = OpenCodeAdapter;
    let mut execution = short_idle_execution();
    execution.idle_recovery_policy.idle_timeout = Duration::from_secs(1);
    let idle_notes = execution.idle_recovery_notes.clone();

    let response = open_code
        .execute(HarnessRequest {
            harness: HarnessKind::OpenCode,
            harness_role: Some(HarnessRole::Git),
            step_id: "opencode".into(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response
            .output
            .as_ref()
            .and_then(HarnessOutput::json)
            .unwrap()["partial"],
        "partial before idle\n"
    );
    assert_eq!(
        fs::read_to_string(cwd.join("partial.txt")).unwrap(),
        "partial before idle\n"
    );
    assert!(response.stderr.contains("idle recovery 1/1"));
    assert_eq!(idle_notes.lock().unwrap().len(), 1);
    let records = shim.records();
    assert_eq!(records.len(), 2);
    assert!(records[1].args.iter().any(|arg| {
        arg.contains("Continue from the interrupted or stalled work") && arg.contains(TEST_PROMPT)
    }));
}

#[cfg(not(windows))]
#[tokio::test(flavor = "current_thread")]
async fn headless_pty_idle_recovery_writes_continue_before_completion() {
    let shim = HarnessCliShim::new(ShimMode::HeadlessIdleThenContinue);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;
    let mut execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();
    let stderr_path = cwd.join("headless.stderr");
    execution.stderr_log_path = Some(stderr_path.clone());

    let response = claude
        .execute(HarnessRequest {
            harness: HarnessKind::Claude,
            harness_role: Some(HarnessRole::WorkflowReview),
            step_id: "review".into(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response
            .output
            .as_ref()
            .and_then(HarnessOutput::json)
            .unwrap()["continued"],
        true
    );
    assert_eq!(idle_notes.lock().unwrap().len(), 1);
    assert!(
        fs::read_to_string(stderr_path)
            .unwrap()
            .contains("idle recovery 1/1")
    );
}

#[cfg(not(windows))]
#[tokio::test(flavor = "current_thread")]
async fn headless_pty_zero_timeout_allows_completion() {
    let shim = HarnessCliShim::new(ShimMode::HeadlessJson);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;

    let response = tokio::time::timeout(
        Duration::from_secs(2),
        execute_adapter_with_role(
            &claude,
            HarnessKind::Claude,
            Some(HarnessRole::WorkflowReview),
            &cwd,
            HarnessOptions::default(),
            StepMode::ReadOnly,
            PermissionPosture::ReadOnly,
            Duration::ZERO,
        ),
    )
    .await
    .expect("zero timeout should not hang")
    .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(
            json!({"harness": "claude", "ok": true})
        ))
    );
}
