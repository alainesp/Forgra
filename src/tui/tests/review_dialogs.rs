use super::*;

#[test]
fn review_effort_antigravity_implicit_baseline_and_execution_evidence() {
    use crate::task_runner::review_effort::ReviewEffortContext;
    let (_temp, root) = temp_root();
    let mut run = reworkable_review_blocked_task(&root);
    let meta = &mut run.metadata;
    let mut step = meta
        .graph
        .as_ref()
        .unwrap()
        .step("implement")
        .unwrap()
        .clone();
    step.harness = HarnessKind::FakeAntigravity;
    meta.runtime_options
        .get_or_insert_default()
        .review_rework_effort = crate::harness_config::ReviewReworkEffort::Adaptive;
    let mut audit = dashboard_harness_invocation_audit(
        "implement",
        1,
        HarnessInvocationStatus::Completed,
        "Gemini 4 Neon (Medium)",
        StepUsageMetrics::default(),
    );
    audit.harness = step.harness;
    audit.requested_model = None;
    audit.actual.as_mut().unwrap().effort = Some("Medium".into());
    let now = OffsetDateTime::UNIX_EPOCH;
    meta.record_step_execution_start("implement", 10, now);
    meta.step_executions.last_mut().unwrap().invocation = Some(Box::new((&audit).into()));
    let context = |meta: &TaskMetadata| {
        ReviewEffortContext::new(
            meta,
            "review",
            &step,
            &Default::default(),
            &Default::default(),
        )
    };
    let review = serde_json::from_value(
        json!({"blockers":[{"impact":"high","issue":"A"},{"impact":"high","issue":"B"}]}),
    )
    .unwrap();
    audit.requested_model = Some("Gemini 4 Neon".into());
    meta.step_executions.last_mut().unwrap().invocation = Some(Box::new((&audit).into()));
    let default = context(meta);
    assert!(default.levels.is_empty());
    assert_eq!(default.resolve(&review, &[0, 1], None).requested, None);
    audit.requested_model = None;
    audit.actual.as_mut().unwrap().model = Some("Gemini 4 Argon (Medium)".into());
    meta.step_executions.last_mut().unwrap().invocation = Some(Box::new((&audit).into()));
    let mut draft = ReviewDraft {
        pending: None,
        choices: Default::default(),
        context: Some(context(meta)),
        checkpoint: crate::task_runner::ReviewCheckpoint::new(meta, "review", review.clone())
            .unwrap(),
        checked: vec![true, true],
        effort: None,
        picker: None,
        reviewed_by: None,
        cursor: 0,
        reveal_cursor: false,
        error: None,
    };
    assert_eq!(
        draft.recommendation().unwrap().model.as_deref(),
        Some("Gemini Argon")
    );
    let preview = super::super::model_execution::repair_preview(&draft).unwrap();
    assert_eq!(preview.provider, "Antigravity");
    assert_eq!(preview.model, "Neon");
    assert_eq!(preview.effort, "Auto · High");
    draft.effort = Some("Low".into());
    let preview = super::super::model_execution::repair_preview(&draft).unwrap();
    assert_eq!(preview.effort, "Low");
    assert_eq!(preview.auto_target, "High");
    assert!(
        preview
            .explanation
            .starts_with("You chose Low. Auto would use High")
    );
    audit.actual.as_mut().unwrap().model = Some("Gemini 4 Neon (Medium)".into());
    meta.step_executions.last_mut().unwrap().invocation = Some(Box::new((&audit).into()));
    let first = context(meta).resolve(&review, &[0, 1], None);
    assert_eq!(first.requested.as_deref(), Some("High"));
    meta.record_step_execution_start("implement", 11, now);
    let exec = meta.step_executions.last_mut().unwrap();
    exec.review_effort = Some(Box::new(first));
    exec.completed_at = Some(now);
    audit.requested_effort = Some("High".into());
    audit.actual = None;
    exec.invocation = Some(Box::new((&audit).into()));
    assert_eq!(
        super::super::tasks::review_effort_details(exec).unwrap(),
        "Adaptive · 2 High · Requested High · Unconfirmed"
    );
    exec.invocation.as_mut().unwrap().actual_effort = Some("Medium".into());
    assert!(
        super::super::tasks::review_effort_details(exec)
            .unwrap()
            .ends_with("Requested High · Confirmed Medium")
    );
    meta.record_step_execution_start("implement", 12, now);
    meta.step_executions.last_mut().unwrap().completed_at = Some(now);
    assert_eq!(
        context(meta)
            .resolve(&review, &[0], None)
            .requested
            .as_deref(),
        Some("XHigh")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_auto_approval_policy_resolves_allowlisted_command_without_prompt() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    let params = json!({ "command": "git status" });

    let approved = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 7,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 1,
                turn_generation: 3,
            },
            base_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: None,
            app_tx,
        },
        method: "item/commandExecution/requestApproval",
        params: &params,
    })
    .await
    .unwrap();

    assert!(approved);
    let message = app_rx.try_recv().expect("approval policy output");
    assert!(matches!(
        message,
        TuiMessage::Session(TuiSessionMessage::CodexEvent {
            identity: CodexSessionTurnIdentity { tab_id: 7, turn_index: 1, turn_generation: 3, .. },
            event: CodexSessionEvent::Output { ref chunk },
        }) if chunk.contains("Codex approval approve:")
    ));
    assert!(app_rx.try_recv().is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_auto_approval_policy_prompts_when_decision_asks() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    let params = json!({ "command": "cargo test" });
    let approval = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 8,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 1,
                turn_generation: 4,
            },
            base_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: None,
            app_tx,
        },
        method: "item/commandExecution/requestApproval",
        params: &params,
    });
    tokio::pin!(approval);

    let output = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before prompting: {result:?}"),
            message = app_rx.recv() => message.expect("approval policy output"),
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        output,
        TuiMessage::Session(TuiSessionMessage::CodexEvent {
            identity: CodexSessionTurnIdentity { tab_id: 8, turn_index: 1, turn_generation: 4, .. },
            event: CodexSessionEvent::Output { ref chunk },
        }) if chunk.contains("Codex approval ask:")
    ));
    let question = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before question: {result:?}"),
            message = app_rx.recv() => message.expect("approval question"),
        }
    })
    .await
    .unwrap();
    let TuiMessage::Session(TuiSessionMessage::CodexEvent {
        identity:
            CodexSessionTurnIdentity {
                tab_id: 8,
                turn_index: 1,
                turn_generation: 4,
                ..
            },
        event:
            CodexSessionEvent::UserQuestion {
                explain: None,
                kind,
                options: question_options,
                answer_sender,
                ..
            },
    }) = question
    else {
        panic!("expected Codex approval question");
    };
    assert_eq!(kind, HarnessQuestionKind::CodexAppServerApproval);
    assert_eq!(question_options[0].label, "Approve");
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 0,
            selected_indices: Vec::new(),
            answer: json!({ "answer": "Approve" }),
            notes: None,
        })
        .unwrap();

    assert!(approval.await.unwrap());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_approval_auto_policy_approves_allowlisted_command() {
    let (_temp, root) = temp_root();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    let (app_tx, mut rx) = mpsc::unbounded_channel();
    let params = json!({"command": "git status"});
    let result = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 1,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 0,
                turn_generation: 1,
            },
            base_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: None,
            app_tx,
        },
        method: "item/commandExecution/requestApproval",
        params: &params,
    });
    tokio::select! {
        biased;
        decision = result => assert!(decision.unwrap()),
        message = rx.recv() => panic!("Unexpected dialog for allowlisted command: {}", message.is_some()),
    }
}

#[tokio::test]
async fn review_codex_only_prompts_for_classified_inspections() {
    let (_temp, root) = temp_git_root();
    let command = "item/commandExecution/requestApproval";
    let mut options = codex_launch_options("inspect");
    options.preset = InteractivePreset::Review;
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    for policy in [ApprovalPolicy::Auto] {
        options.harness_options.approval_policy = Some(policy);
        for (method, params, allowed) in [
            (command, json!({"command": "git diff --stat"}), true),
            (command, json!({"command": "git remote -v"}), false),
            (command, json!({"command": "cargo test"}), false),
            (
                command,
                json!({"command": "git status", "additionalPermissions": {"network": true}}),
                false,
            ),
            (command, json!({"command": "git reset --hard"}), false),
            (
                "item/fileChange/requestApproval",
                json!({"path":"tracked.txt"}),
                false,
            ),
            (
                "item/permissions/requestApproval",
                json!({"permissions":{}}),
                false,
            ),
        ] {
            let (app_tx, mut rx) = mpsc::unbounded_channel();
            let result = resolve_codex_session_approval(CodexSessionApprovalRequest {
                context: CodexSessionApprovalContext {
                    identity: CodexSessionTurnIdentity {
                        tab_id: 1,
                        session_id: uuid::Uuid::new_v4(),
                        turn_index: 0,
                        turn_generation: 1,
                    },
                    base_dir: &root,
                    options: &options,
                    cancellation_token: CancellationToken::new(),
                    output_buffer: None,
                    app_tx,
                },
                method,
                params: &params,
            });
            tokio::select! {
                biased;
                decision = result => assert_eq!(decision.unwrap(), allowed, "{method} {params}"),
                message = rx.recv() => panic!("Unexpected dialog for {method} {params}: {}", message.is_some()),
            }
        }
    }
}

#[tokio::test]
async fn review_elicitation_always_prompts() {
    for policy in [ApprovalPolicy::FullAccess, ApprovalPolicy::Auto] {
        let mut options = codex_launch_options("prompt");
        options.preset = InteractivePreset::Review;
        options.harness_options.approval_policy = Some(policy);
        assert_codex_prompt(options, "mcpServer/elicitation/request").await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_approval_approves_selected_approve_with_notes() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    // An undecided command still opens the one-time approval question.
    let params = json!({ "command": "cargo test" });
    let approval = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 10,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 1,
                turn_generation: 6,
            },
            base_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: None,
            app_tx,
        },
        method: "item/commandExecution/requestApproval",
        params: &params,
    });
    tokio::pin!(approval);

    let mut question = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before question: {result:?}"),
            message = app_rx.recv() => message.expect("approval question"),
        }
    })
    .await
    .unwrap();
    // The decision output chunk precedes the question.
    while !matches!(
        question,
        TuiMessage::Session(TuiSessionMessage::CodexEvent {
            event: CodexSessionEvent::UserQuestion { .. },
            ..
        })
    ) {
        question = app_rx.recv().await.expect("approval question");
    }
    let TuiMessage::Session(TuiSessionMessage::CodexEvent {
        event: CodexSessionEvent::UserQuestion { answer_sender, .. },
        ..
    }) = question
    else {
        panic!("expected Codex approval question");
    };
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 0,
            selected_indices: Vec::new(),
            answer: json!({ "index": 1, "answer": "Deny" }),
            notes: Some("freeform notes".to_owned()),
        })
        .unwrap();

    assert!(approval.await.unwrap());
}

#[test]
fn native_approval_review_replay_is_redacted_and_separate_from_execution() {
    let mut events = vec![];
    for status in ["inProgress", "approved", "denied", "timedOut", "aborted"] {
        let phase = if status == "inProgress" {
            "started"
        } else {
            "completed"
        };
        let p = json!({"threadId":"t","turnId":"u","reviewId":if status=="inProgress"{"approved"}else{status},"targetItemId":null,
            "review":{"status":status,"riskLevel":"high","rationale":"API_KEY=secretvalue"},"decisionSource":"policy","action":{"command":"cargo test"}});
        let raw = crate::codex_app_server::CodexAppServerMessage::parse_raw_json_rpc(
            json!({"method":format!("item/autoApprovalReview/{phase}"),"params":p}).to_string(),
        );
        assert!(!raw.raw().contains("secretvalue"));
        assert!(
            crate::harness_adapters::normalize_codex_jsonl_display_text(raw.raw())
                .unwrap()
                .contains("Auto-review")
        );
        events.push(
            crate::codex_semantic::codex_notification_transcript_event(
                &format!("item/autoApprovalReview/{phase}"),
                &p,
                "",
            )
            .unwrap(),
        );
    }
    let md = events
        .iter()
        .map(|event| crate::artifacts::encode_transcript_event(event).unwrap())
        .collect::<String>();
    assert!(!md.contains("secretvalue"));
    let replay = crate::artifacts::decode_transcript_events(&md)
        .unwrap()
        .unwrap();
    let view = render_semantic_transcript_with_options(
        &replay,
        &Default::default(),
        ThemePalette::default(),
        Default::default(),
    );
    assert!(!view.has_running_commands);
    assert_eq!(view.header_lines.len(), 4);
    let text = view.text.to_string();
    for label in ["approved", "denied", "timed out", "aborted"] {
        assert!(text.contains(&format!("Auto-review {label}")), "{text}");
    }
    assert!(!text.contains("pending"));
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    fs::write(&path, md).unwrap();
    let mut folds = TranscriptFoldState::default();
    let indexed = super::super::tasks::indexed_history(&path, &folds, false, None)
        .unwrap()
        .unwrap();
    assert_eq!(indexed.events.len(), replay.len());
    for (loaded, original) in indexed.events.iter().zip(&replay) {
        assert_eq!(loaded.body(), original.body());
    }
    let _guard = super::super::guarded_fs::forbid_io();
    let live = |events: &[crate::artifacts::TranscriptEvent], folds: &TranscriptFoldState| {
        render_semantic_at(
            events,
            folds,
            ThemePalette::default(),
            Default::default(),
            |i| 7 + i,
        )
    };
    let pending = live(&events[..1], &folds);
    folds.toggle(pending.header_lines[0].1);
    let completed = live(&events, &folds);
    assert!(completed.text.to_string().contains("Rationale"));
    assert_eq!(completed.header_lines[0], pending.header_lines[0]);
    let folds = folds.into_saved(&events, 7, &indexed.events, &indexed.event_offsets);
    let expanded = render_semantic_at(
        &indexed.events,
        &folds,
        ThemePalette::default(),
        Default::default(),
        |i| indexed.event_offsets[i],
    );
    assert_eq!(folds.selected, Some(expanded.header_lines[0].1));
    let text = expanded.text.to_string();
    assert!(
        text.contains("Rationale") && text.contains("Risk"),
        "{text}"
    );
    assert!(!text.contains("secretvalue"));
}
