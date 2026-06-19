use super::support::*;

#[tokio::test]
async fn fake_harnesses_simulate_codex_claude_antigravity_and_open_code() {
    let (_temp, cwd) = temp_utf8_dir();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        ("codex".into(), vec![FakeAction::json(json!({"ok": true}))]),
        ("claude".into(), vec![FakeAction::json(json!({"ok": true}))]),
        (
            "antigravity".into(),
            vec![FakeAction::json(json!({"ok": true}))],
        ),
        (
            "opencode".into(),
            vec![FakeAction::json_with_effects(
                json!({"ok": true}),
                [FakeEffect::write_file(
                    "changed.txt".to_owned(),
                    "done".to_owned(),
                )],
            )],
        ),
    ]));

    let mut map = HarnessAdapterMap::new();
    map.insert(HarnessKind::FakeCodex, fake.clone());
    map.insert(HarnessKind::FakeClaude, fake.clone());
    map.insert(HarnessKind::FakeAntigravity, fake.clone());
    map.insert(HarnessKind::FakeOpenCode, fake.clone());

    for (kind, step) in [
        (HarnessKind::FakeCodex, "codex"),
        (HarnessKind::FakeClaude, "claude"),
        (HarnessKind::FakeAntigravity, "antigravity"),
        (HarnessKind::FakeOpenCode, "opencode"),
    ] {
        map.execute(HarnessRequest {
            harness: kind,
            harness_role: None,
            step_id: step.into(),
            skill: None,
            skill_source: None,
            prompt: "test".into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(1),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution::default(),
        })
        .await
        .unwrap();
    }

    assert_eq!(fake.calls(), ["codex", "claude", "antigravity", "opencode"]);
    assert_eq!(fs::read_to_string(cwd.join("changed.txt")).unwrap(), "done");
}

#[tokio::test]
async fn fake_adapter_supports_outcomes_and_prompt_capture() {
    let (_temp, cwd) = temp_utf8_dir();
    let fake = FakeHarnessAdapter::with_actions([
        ("json".into(), vec![FakeAction::json(json!({"ok": true}))]),
        (
            "text".into(),
            vec![FakeAction::text("markdown result".to_owned())],
        ),
        (
            "invalid".into(),
            vec![FakeAction::invalid_json("not valid json".to_owned())],
        ),
        (
            "question".into(),
            vec![FakeAction::ask_user(HarnessUserQuestion {
                question: "Pick one".to_owned(),
                options: vec![UserQuestionOption {
                    label: "First".to_owned(),
                    description: "Use the first option.".to_owned(),
                    recommended: true,
                }],
                kind: HarnessQuestionKind::Clarification,
            })],
        ),
    ]);

    let request = |step_id: &str, output_format| HarnessRequest {
        harness: HarnessKind::FakeCodex,
        harness_role: None,
        step_id: step_id.to_owned(),
        skill: None,
        skill_source: None,
        prompt: "test".into(),
        image_attachments: Vec::new(),
        cwd: cwd.clone(),
        output_schema: json!({}),
        output_format,
        timeout: Duration::from_secs(1),
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: HarnessOptions::default(),
        execution: HarnessExecution::default(),
    };

    let json_response = fake
        .execute(request("json", StepArtifactFormat::Json))
        .await
        .unwrap();
    let text_response = fake
        .execute(request("text", StepArtifactFormat::Markdown))
        .await
        .unwrap();
    let invalid_response = fake
        .execute(request("invalid", StepArtifactFormat::Json))
        .await
        .unwrap();
    let question_response = fake
        .execute(request("question", StepArtifactFormat::Markdown))
        .await
        .unwrap();

    assert_eq!(
        json_response.output,
        Some(HarnessOutput::Json(json!({"ok": true})))
    );
    assert_eq!(
        text_response.output,
        Some(HarnessOutput::Markdown("markdown result".to_owned()))
    );
    assert_eq!(invalid_response.stdout, "not valid json");
    assert_eq!(
        question_response
            .user_question
            .as_ref()
            .map(|question| question.question.as_str()),
        Some("Pick one")
    );

    let requests = fake.requests();
    let prompts = [
        json_response.final_prompt.as_deref(),
        text_response.final_prompt.as_deref(),
        invalid_response.final_prompt.as_deref(),
        question_response.final_prompt.as_deref(),
    ];
    for (request, prompt) in requests.iter().zip(prompts) {
        assert_eq!(Some(request.prompt.as_str()), prompt);
    }
}

#[tokio::test]
async fn fake_adapter_runs_effects_in_order_before_json_outcome() {
    let (_temp, cwd) = temp_utf8_dir();
    let transcript_path = cwd.join("transcript.log");
    let fake = FakeHarnessAdapter::with_actions([(
        "effects".into(),
        vec![FakeAction::json_with_effects(
            json!({"ok": true}),
            [
                FakeEffect::write_file("ordered.txt".to_owned(), "first".to_owned()),
                FakeEffect::write_file("ordered.txt".to_owned(), "second".to_owned()),
                FakeEffect::idle_recovery_note("idle recovery".to_owned()),
            ],
        )],
    )]);

    let response = fake
        .execute(HarnessRequest {
            harness: HarnessKind::FakeCodex,
            harness_role: None,
            step_id: "effects".into(),
            skill: None,
            skill_source: None,
            prompt: "test".into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(1),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                transcript_log_path: Some(transcript_path.clone()),
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap();

    assert_eq!(response.output, Some(HarnessOutput::Json(json!({"ok": true}))));
    assert_eq!(
        fs::read_to_string(cwd.join("ordered.txt")).unwrap(),
        "second"
    );
    assert_eq!(
        fs::read_to_string(transcript_path).unwrap(),
        "idle recovery\n{\"ok\":true}"
    );
}

#[tokio::test]
async fn fake_adapter_streams_log_events_and_log_files() {
    let (_temp, cwd) = temp_utf8_dir();
    let fake = FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::stream(
            vec!["first\n".into(), "second\n".into()],
            vec!["warn\n".into()],
            json!({"ok": true}),
        )],
    )]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let stdout_path = cwd.join("plan.stdout");
    let stderr_path = cwd.join("plan.stderr");
    let transcript_path = cwd.join("transcript.log");

    let response = fake
        .execute(HarnessRequest {
            harness: HarnessKind::FakeCodex,
            harness_role: None,
            step_id: "plan".into(),
            skill: None,
            skill_source: None,
            prompt: "test".into(),
            image_attachments: Vec::new(),
            cwd: cwd.clone(),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(1),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution {
                event_sender: Some(tx),
                stdout_log_path: Some(stdout_path.clone()),
                stderr_log_path: Some(stderr_path.clone()),
                transcript_log_path: Some(transcript_path.clone()),
                attempt: 2,
                ..HarnessExecution::default()
            },
        })
        .await
        .unwrap();

    assert!(response.stdout.contains("first"));
    assert!(response.stdout.contains(r#"{"ok":true}"#));
    assert_eq!(fs::read_to_string(stdout_path).unwrap(), response.stdout);
    assert_eq!(fs::read_to_string(stderr_path).unwrap(), "warn\n");
    assert!(!transcript_path.exists());

    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    assert!(events.iter().any(|event| {
        matches!(event, HarnessStreamEvent::Stdout { chunk, .. } if chunk == "first\n")
    }));
    assert!(events.iter().any(|event| {
        matches!(event, HarnessStreamEvent::Stderr { chunk, .. } if chunk == "warn\n")
    }));
}
