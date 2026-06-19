use super::support::*;

#[test]
fn codex_app_server_plan_mode_is_passed_to_thread_and_turn_settings() {
    let (_temp, cwd) = temp_utf8_dir();
    let request = harness_request_for_command_contract(
        cwd,
        Some(HarnessRole::WorkflowPlan),
        HarnessOptions {
            model: Some("codex-model".to_owned()),
            effort: Some("high".to_owned()),
            codex_sandbox: None,
            approval_policy: None,
        },
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Markdown,
    );
    let input = vec![json!({
        "type": "text",
        "text": TEST_PROMPT,
        "text_elements": []
    })];

    let thread_params = codex_thread_start_params(&request);
    let turn_params = codex_turn_start_params(&request, "thread_fake", input);

    assert_eq!(thread_params["reasoningEffort"], json!("high"));
    assert_eq!(turn_params["reasoningEffort"], json!("high"));
    assert!(thread_params.get("effort").is_none());
    assert!(turn_params.get("effort").is_none());
    assert_eq!(
        thread_params["config"]["collaborationMode"]["mode"],
        json!("plan")
    );
    assert_eq!(
        thread_params["config"]["collaborationMode"]["settings"]["reasoning_effort"],
        json!("high")
    );
    assert_eq!(turn_params["collaborationMode"]["mode"], json!("plan"));
    assert_eq!(
        turn_params["collaborationMode"]["settings"]["model"],
        json!("codex-model")
    );
    assert_eq!(
        turn_params["collaborationMode"]["settings"]["reasoning_effort"],
        json!("high")
    );
    assert_eq!(
        turn_params["collaborationMode"]["settings"]["developer_instructions"],
        Value::Null
    );
}

#[test]
fn codex_app_server_non_plan_uses_reasoning_effort_for_thread_and_turn() {
    let (_temp, cwd) = temp_utf8_dir();
    let request = harness_request_for_command_contract(
        cwd,
        Some(HarnessRole::WorkflowImplement),
        HarnessOptions {
            model: Some("codex-model".to_owned()),
            effort: Some("medium".to_owned()),
            codex_sandbox: None,
            approval_policy: None,
        },
        PermissionPosture::WorkspaceWrite,
        StepArtifactFormat::Json,
    );
    let input = vec![json!({
        "type": "text",
        "text": TEST_PROMPT,
        "text_elements": []
    })];

    let thread_params = codex_thread_start_params(&request);
    let turn_params = codex_turn_start_params(&request, "thread_fake", input);

    assert_eq!(thread_params["reasoningEffort"], json!("medium"));
    assert_eq!(turn_params["reasoningEffort"], json!("medium"));
    assert!(thread_params.get("effort").is_none());
    assert!(turn_params.get("effort").is_none());
    assert_eq!(
        thread_params["config"]["collaborationMode"]["mode"],
        json!("default")
    );
    assert_eq!(
        turn_params["collaborationMode"]["mode"],
        json!("default")
    );
}

#[test]
fn codex_app_server_no_role_sends_default_collaboration_mode() {
    let (_temp, cwd) = temp_utf8_dir();
    let request = harness_request_for_command_contract(
        cwd,
        None,
        HarnessOptions {
            model: Some("codex-model".to_owned()),
            effort: Some("medium".to_owned()),
            codex_sandbox: None,
            approval_policy: None,
        },
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Markdown,
    );
    let input = vec![json!({
        "type": "text",
        "text": TEST_PROMPT,
        "text_elements": []
    })];

    let thread_params = codex_thread_start_params(&request);
    let turn_params = codex_turn_start_params(&request, "thread_fake", input);

    assert_eq!(
        thread_params["config"]["collaborationMode"]["mode"],
        json!("default")
    );
    assert_eq!(
        turn_params["collaborationMode"]["mode"],
        json!("default")
    );
    assert_eq!(
        turn_params["collaborationMode"]["settings"]["model"],
        json!("codex-model")
    );
    assert_eq!(
        turn_params["collaborationMode"]["settings"]["reasoning_effort"],
        json!("medium")
    );
}

#[test]
fn codex_app_server_infers_role_default_effort_when_unset() {
    let (_temp, cwd) = temp_utf8_dir();
    for (role, expected_effort) in [
        (HarnessRole::WorkflowPlan, "xhigh"),
        (HarnessRole::WorkflowImplement, "high"),
        (HarnessRole::WorkflowReview, "xhigh"),
        (HarnessRole::LegacyTriage, "medium"),
        (HarnessRole::Git, "medium"),
        (HarnessRole::ConflictResolution, "xhigh"),
    ] {
        let request = harness_request_for_command_contract(
            cwd.clone(),
            Some(role),
            HarnessOptions {
                model: Some("codex-model".to_owned()),
                effort: None,
                codex_sandbox: None,
                approval_policy: None,
            },
            PermissionPosture::WorkspaceWrite,
            StepArtifactFormat::Json,
        );
        let input = vec![json!({
            "type": "text",
            "text": TEST_PROMPT,
            "text_elements": []
        })];

        let thread_params = codex_thread_start_params(&request);
        let turn_params = codex_turn_start_params(&request, "thread_fake", input);

        assert_eq!(thread_params["reasoningEffort"], json!(expected_effort));
        assert_eq!(turn_params["reasoningEffort"], json!(expected_effort));
    }
}

#[test]
fn codex_app_server_turn_keeps_process_cwd_separate_from_writable_root() {
    let (_temp, workspace_root) = temp_utf8_dir();
    let process_cwd = workspace_root.join("nested");
    fs::create_dir_all(&process_cwd).unwrap();
    let mut request = harness_request_for_command_contract(
        process_cwd.clone(),
        Some(HarnessRole::WorkflowImplement),
        HarnessOptions {
            codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
            ..HarnessOptions::default()
        },
        PermissionPosture::WorkspaceWrite,
        StepArtifactFormat::Json,
    );
    request.execution.workspace_writable_root = Some(workspace_root.clone());
    let input = vec![json!({
        "type": "text",
        "text": TEST_PROMPT,
        "text_elements": []
    })];

    let turn_params = codex_turn_start_params(&request, "thread_fake", input);

    assert_eq!(turn_params["cwd"], json!(process_cwd.as_str()));
    assert_eq!(
        turn_params["sandboxPolicy"]["writableRoots"],
        json!([workspace_root.as_str()])
    );
}

#[test]
fn codex_app_server_turn_input_includes_local_images_after_text() {
    let (_temp, cwd) = temp_utf8_dir();
    let image_path = cwd.join("screenshot.png");
    let mut request = harness_request_for_command_contract(
        cwd,
        None,
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Markdown,
    );
    request.image_attachments = vec![HarnessImageAttachment {
        name: "screenshot.png".to_owned(),
        path: image_path.clone(),
        mime_type: "image/png".to_owned(),
        width: 640,
        height: 480,
        size_bytes: 12_345,
    }];

    let input = codex_turn_input(&request).unwrap();

    assert_eq!(
        input,
        vec![
            json!({
                "type": "text",
                "text": TEST_PROMPT,
                "text_elements": []
            }),
            json!({
                "type": "localImage",
                "path": image_path.as_str(),
                "detail": null
            })
        ]
    );
}

#[test]
fn codex_app_server_other_user_input_uses_tui_custom_answer_label() {
    let options = codex_user_question_options(&json!({
        "options": [
            {
                "label": "Use default",
                "description": "Use the generated default."
            }
        ],
        "isOther": true
    }));

    assert_eq!(options.len(), 2);
    assert_eq!(options[1].label, "None of the above");
    assert_eq!(
        options[1].description,
        "Provide the answer in notes or type it in the CLI."
    );
}

#[test]
fn codex_app_server_user_input_question_carries_kind() {
    let question = codex_harness_user_question(&json!({
        "questions": [{
            "id": "q1",
            "header": "Question 1/1",
            "question": "For staged rows, choose how to proceed.",
            "options": []
        }]
    }))
    .unwrap();

    assert_eq!(question.kind, HarnessQuestionKind::CodexAppServerUserInput);
    assert_eq!(
        question.question,
        "Question 1/1\nFor staged rows, choose how to proceed."
    );
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_context_compaction_emits_one_semantic_notice() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppContextCompaction);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

    let response = codex
        .execute(HarnessRequest {
            harness: HarnessKind::Codex,
            harness_role: Some(HarnessRole::WorkflowReview),
            step_id: "review".into(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd,
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                event_sender: Some(event_sender),
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert_eq!(response.usage.context_window_compactions, 1);
    assert!(!response.stdout.contains("Context compacted"));
    assert!(!response.stderr.contains("Context compacted"));

    let mut notice_count = 0;
    let mut raw_stream = String::new();
    while let Ok(event) = event_receiver.try_recv() {
        match event {
            HarnessStreamEvent::SemanticTranscript { event, .. }
                if is_context_compaction_notice(&event) =>
            {
                notice_count += 1;
            }
            HarnessStreamEvent::Stdout { chunk, .. } | HarnessStreamEvent::Stderr { chunk, .. } => {
                raw_stream.push_str(&chunk)
            }
            _ => {}
        }
    }

    assert_eq!(notice_count, 1);
    assert!(!raw_stream.contains("Context compacted"), "{raw_stream}");
}

#[tokio::test(flavor = "current_thread")]
async fn codex_process_pool_reuses_same_directory_process() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let pool = CodexProcessPool::new();
    let owner = pool.acquire_owner(&cwd).unwrap();
    let codex = CodexAdapter;

    let mut first = harness_request_for_command_contract(
        cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    first.execution.codex_process_owner = Some(owner.clone());
    let first = codex.execute(first).await.unwrap();

    let mut second = harness_request_for_command_contract(
        cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    second.execution.codex_process_owner = Some(owner.clone());
    let second = codex.execute(second).await.unwrap();

    let records = shim.records();
    assert_eq!(records.len(), 1);
    assert_codex_app_server_record(&records[0], &cwd);
    assert!(first.stderr.contains("Codex app-server process spawned"));
    assert!(second.stderr.contains("Codex app-server process reused"));
    let first_actual = first.actual_invocation.unwrap();
    let second_actual = second.actual_invocation.unwrap();
    assert_eq!(
        first_actual.codex_process_key,
        second_actual.codex_process_key
    );
    assert!(first_actual.codex_pool_instance_id.is_some());
    assert_eq!(
        first_actual.codex_pool_instance_id,
        second_actual.codex_pool_instance_id
    );
}

#[tokio::test(flavor = "current_thread")]
async fn codex_process_pool_uses_distinct_processes_for_distinct_directories() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let first_cwd = workdir(&shim);
    let second_cwd = Utf8PathBuf::from_path_buf(shim.path().join("other-work")).unwrap();
    fs::create_dir_all(&second_cwd).unwrap();
    let pool = CodexProcessPool::new();
    let first_owner = pool.acquire_owner(&first_cwd).unwrap();
    let second_owner = pool.acquire_owner(&second_cwd).unwrap();
    let codex = CodexAdapter;

    let mut first = harness_request_for_command_contract(
        first_cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    first.execution.codex_process_owner = Some(first_owner);
    codex.execute(first).await.unwrap();

    let mut second = harness_request_for_command_contract(
        second_cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    second.execution.codex_process_owner = Some(second_owner);
    codex.execute(second).await.unwrap();

    let records = shim.records();
    assert_eq!(records.len(), 2);
    assert_codex_app_server_record(&records[0], &first_cwd);
    assert_codex_app_server_record(&records[1], &second_cwd);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_process_pool_borrow_only_probe_releases_created_process() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let pool = CodexProcessPool::new();

    {
        let mut client = pool.borrow(&cwd).await.unwrap();
        client.initialize().await.unwrap();
        assert_eq!(pool.stats().live_workers, 1);
        assert_eq!(pool.stats().borrowers, 1);
    }

    assert_eq!(pool.stats().entries, 0);
    assert_eq!(shim.records().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_process_pool_releases_owned_process_before_reacquire() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let pool = CodexProcessPool::new();
    let codex = CodexAdapter;

    let owner = pool.acquire_owner(&cwd).unwrap();
    let mut first = harness_request_for_command_contract(
        cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    first.execution.codex_process_owner = Some(owner.clone());
    let first = codex.execute(first).await.unwrap();
    drop(owner);
    assert_eq!(pool.stats().entries, 0);

    let owner = pool.acquire_owner(&cwd).unwrap();
    let mut second = harness_request_for_command_contract(
        cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    second.execution.codex_process_owner = Some(owner);
    let second = codex.execute(second).await.unwrap();

    let records = shim.records();
    assert_eq!(records.len(), 2);
    assert!(first.stderr.contains("Codex app-server process spawned"));
    assert!(second.stderr.contains("Codex app-server process spawned"));
}

#[tokio::test(flavor = "current_thread")]
async fn codex_process_owner_shutdown_recreates_process_without_releasing_owner() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let pool = CodexProcessPool::new();
    let owner = pool.acquire_owner(&cwd).unwrap();
    let codex = CodexAdapter;

    let mut first = harness_request_for_command_contract(
        cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    first.execution.codex_process_owner = Some(owner.clone());
    let first = codex.execute(first).await.unwrap();
    assert_eq!(pool.stats().entries, 1);
    assert_eq!(pool.stats().owners, 1);
    assert_eq!(pool.stats().live_workers, 1);

    owner.shutdown_worker().unwrap();
    assert_eq!(pool.stats().entries, 1);
    assert_eq!(pool.stats().owners, 1);
    assert_eq!(pool.stats().live_workers, 0);

    let mut second = harness_request_for_command_contract(
        cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    second.execution.codex_process_owner = Some(owner);
    let second = codex.execute(second).await.unwrap();

    assert_eq!(shim.records().len(), 2);
    assert!(first.stderr.contains("Codex app-server process spawned"));
    assert!(second.stderr.contains("Codex app-server process spawned"));
}

#[tokio::test(flavor = "current_thread")]
async fn codex_process_pool_evicts_dead_process_without_replay() {
    let shim = HarnessCliShim::new(ShimMode::ExitMidTurn);
    let cwd = workdir(&shim);
    let pool = CodexProcessPool::new();
    let owner = pool.acquire_owner(&cwd).unwrap();
    let codex = CodexAdapter;

    let mut request = harness_request_for_command_contract(
        cwd.clone(),
        Some(HarnessRole::WorkflowReview),
        HarnessOptions::default(),
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    request.execution.codex_process_owner = Some(owner.clone());
    let error = codex.execute(request).await.unwrap_err();

    let message = format!("{error:#}");
    assert!(
        message.contains("fake codex exited mid-turn")
            || message.contains("codex app-server exited without a response"),
        "{message}"
    );
    assert_eq!(shim.records().len(), 1);
    assert_eq!(pool.stats().owners, 1);
    assert_eq!(pool.stats().live_workers, 0);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_adapter_uses_app_server() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;

    execute_adapter_with_role(
        &codex,
        HarnessKind::Codex,
        Some(HarnessRole::WorkflowReview),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let records = shim.records();
    assert_eq!(records.len(), 1);
    assert_codex_app_server_record(&records[0], &cwd);
    assert!(!records[0].args.iter().any(|arg| arg == "exec"));
    assert!(!records[0].args.iter().any(|arg| arg == "--output-schema"));
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_extracts_final_text_without_tool_output() {
    let shim = HarnessCliShim::new(ShimMode::NotLoadedMixedOutput);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;

    let response = execute_adapter_with_role(
        &codex,
        HarnessKind::Codex,
        Some(HarnessRole::WorkflowReview),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert!(response.stdout.contains("tool output before final"));
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_does_not_complete_from_streamed_json_without_turn_completed() {
    let shim = HarnessCliShim::new(ShimMode::StreamedJsonNoTurnCompleted);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();

    let error = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap_err();

    let message = format!("{error:#}");
    assert!(message.contains("Codex idle stall"), "{message}");
    assert!(
        message.contains("after 1 idle recovery attempt(s)"),
        "{message}"
    );
    assert_eq!(shim.records().len(), 1);
    assert_eq!(idle_notes.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_queues_user_question_without_live_answer_channel() {
    let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                event_sender: Some(event_sender),
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap();
    assert_eq!(response.usage.tool_calls, 1);
    assert_eq!(response.usage.tokens_read, 12);
    assert_eq!(response.usage.tokens_written, 5);
    assert_eq!(response.usage.tokens_cached, 3);
    let user_question = response.user_question.unwrap();
    assert_eq!(user_question.question, "Need input\nChoose an answer");
    assert_eq!(user_question.options.len(), 2);
    assert_eq!(user_question.options[0].label, "First");
    assert_eq!(user_question.options[1].label, "Second");
    let mut emitted_user_question = false;
    while let Ok(event) = event_receiver.try_recv() {
        emitted_user_question |= matches!(event, HarnessStreamEvent::UserQuestion { .. });
    }
    assert!(!emitted_user_question);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_live_question_errors_when_event_channel_closed() {
    let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (event_sender, event_receiver) = mpsc::unbounded_channel();
    drop(event_receiver);
    let (_answer_sender, answer_receiver) = std::sync::mpsc::channel();

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        codex.execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                event_sender: Some(event_sender),
                live_answer_receiver: Some(Arc::new(Mutex::new(answer_receiver))),
                ..HarnessExecution::default()
            },
        }),
    )
    .await
    .expect("adapter should fail instead of hanging");

    let error = result.unwrap_err();
    assert!(
        format!("{error:#}").contains("live harness event channel closed"),
        "{error:#}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_grants_requested_permissions_on_approval() {
    let shim = HarnessCliShim::new(ShimMode::RequestPermissionsApproval);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 0,
            answer: json!({"index": 1, "answer": "Deny"}),
            notes: Some("freeform approval notes".to_owned()),
        })
        .unwrap();

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                live_answer_receiver: Some(Arc::new(Mutex::new(answer_receiver))),
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_approval_denies_selected_deny_even_when_notes_approve() {
    let shim = HarnessCliShim::new(ShimMode::RequestPermissionsApproval);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 1,
            answer: json!({"index": 2, "answer": "Approve"}),
            notes: Some("approve".to_owned()),
        })
        .unwrap();

    let result = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                live_answer_receiver: Some(Arc::new(Mutex::new(answer_receiver))),
                ..HarnessExecution::default()
            },
        })
        .await;

    let error = result.unwrap_err();
    assert!(
        format!("{error:#}")
            .contains("permission approval response did not include requested permissions"),
        "{error:#}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_timeout_pauses_while_waiting_for_live_answer() {
    let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(1200));
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 1,
                answer: json!({"answer": "Second"}),
                notes: None,
            })
            .unwrap();
    });

    let response = codex
        .execute(HarnessRequest {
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
                live_answer_receiver: Some(Arc::new(Mutex::new(answer_receiver))),
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_idle_heartbeat_continues_same_thread_without_interrupt() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppIdleRecovery);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    let actual = response.actual_invocation.unwrap();
    assert_eq!(actual.thread_id.as_deref(), Some("thread_fake"));
    assert_eq!(shim.records().len(), 1);
    assert!(response.stderr.contains("idle recovery 1/1"));
    assert!(!response.stderr.contains("turn interrupt received"));
    assert!(
        response
            .stderr
            .contains("continuation turn on same thread after interrupt: false")
    );
    assert_eq!(idle_notes.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_ignores_stale_turn_notifications_before_continuation_start_response() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppIdleRecoveryStaleTurn);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
    let mut execution = short_idle_execution();
    execution.event_sender = Some(event_sender);

    let response = codex
        .execute(HarnessRequest {
            harness: HarnessKind::Codex,
            harness_role: Some(HarnessRole::WorkflowReview),
            step_id: "review".into(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Markdown,
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output.as_ref().and_then(HarnessOutput::markdown),
        Some("{\"harness\":\"codex\",\"turn\":2}")
    );
    assert_eq!(response.usage.tool_calls, 1);
    assert_eq!(response.usage.tokens_read, 12);
    assert_eq!(response.usage.tokens_written, 5);
    assert_eq!(response.usage.tokens_cached, 3);
    assert!(response.stdout.contains("\"turn\":2"));
    assert!(!response.stdout.contains("stale agent delta from turn 1"));
    assert!(!response.stdout.contains("stale tool output from turn 1"));
    assert!(
        response
            .stderr
            .contains("Rejected stale Codex app-server notification item/agentMessage/delta")
    );
    assert!(response.stderr.contains(
        "Rejected stale Codex app-server notification item/commandExecution/outputDelta"
    ));
    assert!(
        response
            .stderr
            .contains("Rejected stale Codex app-server notification item/completed")
    );
    assert!(
        response
            .stderr
            .contains("Rejected stale Codex app-server notification turn/completed")
    );
    assert!(
            response.stderr.contains(
                "expected threadId=thread_fake turnId=turn_fake_2; actual threadId=thread_fake turnId=turn_fake_1"
            )
        );
    assert!(
        !response
            .stderr
            .contains("\"method\":\"item/agentMessage/delta\"")
    );

    let mut events = Vec::new();
    while let Ok(event) = event_receiver.try_recv() {
        events.push(event);
    }
    let semantic_events = events
        .iter()
        .filter_map(|event| {
            if let HarnessStreamEvent::SemanticTranscript { event, .. } = event {
                Some(format!("{event:?}"))
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        semantic_events.contains("\\\"turn\\\":2"),
        "{semantic_events}"
    );
    assert!(
        !semantic_events.contains("stale agent delta from turn 1"),
        "{semantic_events}"
    );
    assert!(
        !semantic_events.contains("stale tool output from turn 1"),
        "{semantic_events}"
    );
    assert!(
        !semantic_events.contains("stale_cmd_fake"),
        "{semantic_events}"
    );

    let stdout_events = events
        .iter()
        .filter_map(|event| {
            if let HarnessStreamEvent::Stdout { chunk, .. } = event {
                Some(chunk.as_str())
            } else {
                None
            }
        })
        .collect::<String>();
    assert!(stdout_events.contains("\"turn\":2"), "{stdout_events}");
    assert!(
        !stdout_events.contains("stale agent delta from turn 1"),
        "{stdout_events}"
    );
    assert!(
        !stdout_events.contains("stale tool output from turn 1"),
        "{stdout_events}"
    );

    let max_streamed_tool_calls = events
        .iter()
        .filter_map(|event| {
            if let HarnessStreamEvent::Usage { usage, .. } = event {
                Some(usage.tool_calls)
            } else {
                None
            }
        })
        .max()
        .unwrap_or_default();
    assert_eq!(max_streamed_tool_calls, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_active_heartbeat_waits_without_recovery_note() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatActiveCompletes);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert_eq!(shim.records().len(), 1);
    assert!(!response.stderr.contains("idle recovery"));
    assert!(idle_notes.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_heartbeat_interleaved_completion_finishes_without_recovery() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatInterleavedCompleted);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert_eq!(shim.records().len(), 1);
    assert!(!response.stderr.contains("idle recovery"));
    assert!(idle_notes.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_heartbeat_interleaved_user_input_is_returned() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatInterleavedUserInput);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    let user_question = response.user_question.unwrap();
    assert_eq!(user_question.question, "Need input\nChoose an answer");
    assert_eq!(user_question.options.len(), 2);
    assert_eq!(shim.records().len(), 1);
    assert!(!response.stderr.contains("idle recovery"));
    assert!(idle_notes.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_heartbeat_timeout_user_input_is_answered_without_recovery() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatTimeoutUserInput);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 0,
            answer: json!({"answer": "First"}),
            notes: None,
        })
        .unwrap();
    let mut execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();
    execution.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert_eq!(shim.records().len(), 1);
    assert!(!response.stderr.contains("idle recovery"));
    assert!(idle_notes.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_heartbeat_interleaved_approval_is_answered() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatInterleavedApproval);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 0,
            answer: json!({"answer": "Approve"}),
            notes: None,
        })
        .unwrap();
    let mut execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();
    execution.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert_eq!(shim.records().len(), 1);
    assert!(!response.stderr.contains("idle recovery"));
    assert!(idle_notes.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_heartbeat_timeout_approval_is_answered_without_recovery() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatTimeoutApproval);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 0,
            answer: json!({"answer": "Approve"}),
            notes: None,
        })
        .unwrap();
    let mut execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();
    execution.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert_eq!(shim.records().len(), 1);
    assert!(!response.stderr.contains("idle recovery"));
    assert!(idle_notes.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_heartbeat_request_failure_recovers_same_server() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatReadError);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert_eq!(shim.records().len(), 1);
    assert!(response.stderr.contains("idle recovery 1/1"));
    assert!(response.stderr.contains("thread read failed"));
    assert!(
        response
            .stderr
            .contains("request-failure recovery after interrupt: true")
    );
    let notes = idle_notes.lock().unwrap();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("thread read failed"));
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_heartbeat_system_error_restarts_after_recovery_failure() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppHeartbeatSystemErrorRestart);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert_eq!(shim.records().len(), 2);
    assert!(response.stderr.contains("idle recovery 1/1"));
    assert!(response.stderr.contains("reported status systemError"));
    assert!(response.stderr.contains("turn interrupt received"));
    assert!(response.stderr.contains("same-server continuation failed"));
    assert!(
        response
            .stderr
            .contains("restarting app-server with a continuation prompt")
    );
    assert!(
        response
            .stderr
            .contains("restart fallback continuation prompt received")
    );
    assert_eq!(idle_notes.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_live_question_pauses_idle_recovery() {
    let shim = HarnessCliShim::new(ShimMode::RequestUserInput);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (answer_sender, answer_receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(350));
        answer_sender
            .send(HarnessLiveAnswer {
                selected_index: 1,
                answer: json!({"answer": "Second"}),
                notes: None,
            })
            .unwrap();
    });
    let mut execution = short_idle_execution();
    let idle_notes = execution.idle_recovery_notes.clone();
    execution.live_answer_receiver = Some(Arc::new(Mutex::new(answer_receiver)));

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(2),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution,
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert!(!response.stderr.contains("idle recovery"));
    assert!(idle_notes.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_honors_sandbox_override() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;

    execute_adapter_with_role(
        &codex,
        HarnessKind::Codex,
        Some(HarnessRole::WorkflowReview),
        &cwd,
        HarnessOptions {
            model: None,
            effort: None,
            codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
            approval_policy: None,
        },
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let records = shim.records();
    assert_eq!(records.len(), 1);
    assert_codex_app_server_record(&records[0], &cwd);
}

#[cfg(not(windows))]
#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_timeout_fails_even_without_turn_completion() {
    let shim = HarnessCliShim::new(ShimMode::SleepForTimeout);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;

    let error = execute_adapter_with_role(
        &codex,
        HarnessKind::Codex,
        Some(HarnessRole::WorkflowPlan),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(1),
    )
    .await
    .unwrap_err();

    assert!(format!("{error:#}").contains("Codex app-server turn timed out after 1s"));
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_zero_timeout_allows_turn_completion() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;

    let response = tokio::time::timeout(
        Duration::from_secs(2),
        execute_adapter_with_role(
            &codex,
            HarnessKind::Codex,
            Some(HarnessRole::WorkflowPlan),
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
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_bounds_large_raw_stdout_tail_and_keeps_full_log() {
    let shim = HarnessCliShim::new(ShimMode::CodexAppLargeRawStream);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let stdout_path = cwd.join("codex-large.stdout.log");

    let response = codex
        .execute(HarnessRequest {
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
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                stdout_log_path: Some(stdout_path.clone()),
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap();

    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );
    assert!(response.stdout.len() <= HARNESS_OUTPUT_TAIL_CAP);
    let stdout_log = fs::read_to_string(stdout_path).unwrap();
    assert!(stdout_log.len() > HARNESS_OUTPUT_TAIL_CAP);
    assert!(stdout_log.contains("codex-noise"));
    assert!(stdout_log.contains(r#"{"harness":"codex","ok":true}"#));
}

#[tokio::test(flavor = "current_thread")]
async fn codex_app_server_failure_emits_partial_usage_snapshot() {
    let shim = HarnessCliShim::new(ShimMode::NonzeroStderr);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

    let error = codex
        .execute(HarnessRequest {
            harness: HarnessKind::Codex,
            harness_role: Some(HarnessRole::WorkflowReview),
            step_id: "review".into(),
            skill: None,
            skill_source: None,
            prompt: TEST_PROMPT.into(),
            image_attachments: Vec::new(),
            cwd,
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(5),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                event_sender: Some(event_sender),
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap_err();

    assert!(format!("{error:#}").contains("fake harness failure on codex"));
    let mut latest_usage = None;
    while let Ok(event) = event_receiver.try_recv() {
        if let HarnessStreamEvent::Usage { usage, .. } = event {
            latest_usage = Some(usage);
        }
    }
    let usage = latest_usage.expect("partial usage snapshot");
    assert_eq!(usage.tool_calls, 1);
    assert_eq!(usage.tokens_read, 12);
    assert_eq!(usage.tokens_written, 5);
    assert_eq!(usage.tokens_cached, 3);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_windows_sandbox_launch_failure_mentions_profile_override_without_retry() {
    let shim = HarnessCliShim::new(ShimMode::WindowsSandboxFailure);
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
    assert!(message.contains("CreateProcessAsUserW failed: 5"));
    assert!(message.contains("approval_policy: \"full_access\""));
    assert_eq!(shim.records().len(), 1);
}
