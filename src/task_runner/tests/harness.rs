use super::*;

#[tokio::test]
async fn harness_stream_batcher_flushes_on_window_boundary() {
    let mut batcher = HarnessStreamBatcher::default();

    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "first".to_owned(),
            )
            .is_empty()
    );
    tokio::time::sleep(HARNESS_STREAM_BATCH_WINDOW + Duration::from_millis(10)).await;

    assert_eq!(
        batcher.flush_due(),
        vec![HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "first".to_owned(),
        }]
    );
}

#[test]
fn harness_stream_batcher_flushes_at_byte_cap() {
    let mut batcher = HarnessStreamBatcher::default();
    let chunk = "x".repeat(HARNESS_STREAM_BATCH_BYTE_CAP);

    assert_eq!(
        batcher.push(
            BatchedHarnessStreamKind::Stdout,
            "plan".to_owned(),
            chunk.clone()
        ),
        vec![HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk,
        }]
    );
    assert!(!batcher.has_pending());
}

#[test]
fn harness_stream_batcher_preserves_acp_snapshots() {
    let mut batcher = HarnessStreamBatcher::default();
    let event = |body: &str| {
        TranscriptEvent::tool_output(Some("acp/tool".into()), Some("read_file".into()), body)
            .with_item_id(Some("same".into()))
    };
    assert!(batcher.push_semantic("plan".into(), event("a")).is_empty());
    assert_eq!(batcher.push_semantic("plan".into(), event("ab")).len(), 1);
    assert_eq!(batcher.pending_semantic.unwrap().event.body(), "ab");
}

#[test]
fn harness_stream_batcher_flushes_semantic_before_paired_raw_stream() {
    let mut batcher = HarnessStreamBatcher::default();
    let semantic = TranscriptEvent::agent("hello");

    assert!(
        batcher
            .push_semantic("plan".to_owned(), semantic.clone())
            .is_empty()
    );
    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "hello".to_owned(),
            )
            .is_empty()
    );

    assert_eq!(
        batcher.flush(),
        vec![
            HarnessStreamEvent::SemanticTranscript {
                step_id: "plan".to_owned(),
                event: semantic,
            },
            HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "hello".to_owned(),
            },
        ]
    );
}

#[test]
fn raw_harness_stream_after_existing_semantic_transcript_is_recorded_as_tool_output() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let control = TaskControl::default();
    store
        .append_attempt_transcript_event(
            "plan",
            1,
            &TranscriptEvent::tool_output(
                Some("workflow/stdout".to_owned()),
                Some("workflow".to_owned()),
                "preflight\n",
            ),
        )
        .unwrap();
    let mut stream_capture = transcript_stream_capture_for_attempt(&store, "plan", 1).unwrap();

    record_and_forward_batched_harness_events(
        &store,
        &control,
        "plan",
        1,
        &mut stream_capture,
        vec![
            HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "raw stdout\n".to_owned(),
            },
            HarnessStreamEvent::Stderr {
                step_id: "plan".to_owned(),
                chunk: "raw stderr\n".to_owned(),
            },
        ],
    )
    .unwrap();

    let transcript = fs::read_to_string(store.attempt_transcript_artifact_path("plan", 1))
        .expect("read transcript");
    let events = crate::artifacts::decode_transcript_events(&transcript)
        .unwrap()
        .unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[1].body(), "raw stdout\n");
    assert_eq!(events[2].body(), "raw stderr\n");
    assert!(matches!(
        events[1],
        TranscriptEvent::ToolOutput {
            method: Some(ref method),
            name: Some(ref name),
            ..
        } if method == "harness/stdout" && name == "harness"
    ));
    assert!(matches!(
        events[2],
        TranscriptEvent::ToolOutput {
            method: Some(ref method),
            name: Some(ref name),
            ..
        } if method == "harness/stderr" && name == "harness"
    ));
}

#[test]
fn harness_stream_batcher_preserves_order_across_stream_switches() {
    let mut batcher = HarnessStreamBatcher::default();

    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "out1".to_owned(),
            )
            .is_empty()
    );
    assert_eq!(
        batcher.push(
            BatchedHarnessStreamKind::Stderr,
            "plan".to_owned(),
            "err1".to_owned(),
        ),
        vec![HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "out1".to_owned(),
        }]
    );
    assert_eq!(
        batcher.push(
            BatchedHarnessStreamKind::Stdout,
            "review".to_owned(),
            "out2".to_owned(),
        ),
        vec![HarnessStreamEvent::Stderr {
            step_id: "plan".to_owned(),
            chunk: "err1".to_owned(),
        }]
    );
    assert_eq!(
        batcher.flush(),
        vec![HarnessStreamEvent::Stdout {
            step_id: "review".to_owned(),
            chunk: "out2".to_owned(),
        }]
    );
}

#[test]
fn harness_stream_batcher_combines_same_stream_until_completion_flush() {
    let mut batcher = HarnessStreamBatcher::default();

    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "one".to_owned(),
            )
            .is_empty()
    );
    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "two".to_owned(),
            )
            .is_empty()
    );

    assert_eq!(
        batcher.flush(),
        vec![HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "onetwo".to_owned(),
        }]
    );
}

#[tokio::test]
async fn rate_limit_reached_after_implement_preflight_blocks_top_level_harness_invocation() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "implement".into(),
        vec![FakeAction::json(json!({
            "changed_files": [],
            "summary": "implementation complete",
            "validation_summary": "not run"
        }))],
    )]));
    let reader = Arc::new(ScriptedRateLimitReader::with_checks([
        unknown_rate_limit(HarnessKind::Codex),
        reached_rate_limit(HarnessKind::Codex),
    ]));
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    let runner = fake_runner(
        Box::new(SingleStepWorkflow { step: implement }),
        fake.clone(),
    )
    .with_rate_limit_reader(reader.clone());

    let stopped = runner
        .start("single", workflow_input(&target, "test"), 1)
        .await
        .unwrap();

    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert!(fake.calls().is_empty());
    let metadata = ArtifactStore::open(&target, stopped.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let implement = metadata.step("implement").unwrap();
    assert_eq!(implement.status, StepStatus::Blocked);
    assert_eq!(implement.attempts, 1);
    assert!(
        implement
            .error
            .as_deref()
            .is_some_and(|error| error.contains("rate limit reached"))
    );
    assert_eq!(
        reader.calls(),
        [
            RateLimitCheckCall {
                step_id: "implement".to_owned(),
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowImplement),
            },
            RateLimitCheckCall {
                step_id: "implement".to_owned(),
                harness: HarnessKind::Codex,
                harness_role: Some(HarnessRole::WorkflowImplement),
            }
        ]
    );
}

#[tokio::test]
async fn unknown_rate_limit_check_invokes_harness() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(json!({"passed": true, "summary": "ok"}))],
    )]));
    let reader = Arc::new(ScriptedRateLimitReader::with_checks([unknown_rate_limit(
        HarnessKind::FakeCodex,
    )]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
        }),
        fake.clone(),
    )
    .with_rate_limit_reader(reader.clone());

    let completed = runner
        .start("single", workflow_input(&target, "test"), 1)
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan"]);
    assert_eq!(reader.calls().len(), 2);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn run_options_resolve_source_none_and_override_skills() {
    let (_temp, target) = temp_git_repo();
    write_test_skill(&target, "source-skill");
    write_test_skill(&target, "override-skill");
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::json(plan_value("source")),
            FakeAction::json(plan_value("none")),
            FakeAction::json(plan_value("override")),
        ],
    )]));
    let runner = fake_runner(Box::new(SkillWorkflow), fake.clone());
    for options in [
        TaskOptions::default(),
        TaskOptions::with_step_harness_overrides([(
            "plan".to_owned(),
            StepHarnessOverride {
                skill: Some(StepSkillOverride::None),
                ..StepHarnessOverride::default()
            },
        )]),
        TaskOptions::with_step_harness_overrides([(
            "plan".to_owned(),
            StepHarnessOverride {
                skill: Some(StepSkillOverride::Skill("override-skill".to_owned())),
                ..StepHarnessOverride::default()
            },
        )]),
    ] {
        runner
            .start_controlled_with_options(
                "skill_workflow",
                WorkflowInput {
                    user_prompt: "test".into(),
                    target: target.clone(),
                    input: None,
                    image_attachments: Vec::new(),
                },
                1,
                TaskControl::default(),
                options,
            )
            .await
            .unwrap();
    }

    let requests = fake.requests();
    assert!(
        requests[0]
            .prompt
            .starts_with("$source-skill ## User Prompt\ntest")
    );
    assert!(requests[1].prompt.starts_with("## User Prompt\ntest"));
    assert!(
        requests[2]
            .prompt
            .starts_with("$override-skill ## User Prompt\ntest")
    );
}

#[tokio::test]
async fn harness_step_persists_final_adapter_prompt() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("ok"))],
    )]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())
                .unwrap()
                .with_skill("source-skill"),
        }),
        fake.clone(),
    );
    write_test_skill(&target, "source-skill");

    let completed = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let prompt = fs::read_to_string(store.prompt_path("plan")).unwrap();
    assert!(prompt.starts_with("$source-skill ## User Prompt\ntest"));
    assert!(prompt.contains("Respond with JSON matching this schema:"));
}

#[tokio::test]
async fn missing_selected_skill_rejects_run_start() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("source"))],
    )]));
    let runner = fake_runner(Box::new(SkillWorkflow), fake.clone());

    let error = runner
        .start_controlled(
            "skill_workflow",
            WorkflowInput {
                user_prompt: "test".into(),
                target,
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
        )
        .await
        .unwrap_err();
    let error = format!("{error:#}");

    assert!(error.contains("pinning skill selected for step 'plan'"));
    assert!(error.contains("skill 'source-skill' was not discovered"));
    assert!(fake.requests().is_empty());
}

#[cfg(windows)]
#[tokio::test]
async fn start_normalizes_windows_verbatim_target_for_metadata_and_harness_cwd() {
    let (_temp, target) = temp_git_repo();
    let verbatim_target = Utf8PathBuf::from(format!(r"\\?\{}", target));
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- one"))],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());

    let outcome = runner
        .start(
            "readonly",
            WorkflowInput {
                user_prompt: "test".into(),
                target: verbatim_target,
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(!metadata.target.as_str().starts_with(r"\\?\"));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].cwd.as_str().starts_with(r"\\?\"));
}

#[tokio::test]
async fn failed_harness_invocation_persists_queued_usage_snapshot() {
    let usage = StepUsageMetrics {
        tool_calls: 1,
        context_window_compactions: 1,
        tokens_read: 42,
        tokens_written: 7,
        tokens_cached: 11,
        tokens_cache_written: 0,
    };
    let request_usage = vec![crate::artifacts::RequestUsageRecord {
        thread_id: Some("thread-1".to_owned()),
        turn_id: Some("turn-1".to_owned()),
        input_tokens: 42,
        output_tokens: 7,
        cached_input_tokens: 11,
        cache_write_input_tokens: Some(0),
        model: Some("gpt-6-astra".to_owned()),
        service_tier: Some("standard".to_owned()),
        ..crate::artifacts::RequestUsageRecord::default()
    }];
    assert_failed_harness_invocation_persists_usage(usage, request_usage).await;
}

#[tokio::test]
async fn failed_harness_invocation_persists_zero_reset_watermark() {
    let reset = crate::artifacts::RequestUsageRecord {
        thread_id: Some("thread-1".to_owned()),
        turn_id: Some("turn-1".to_owned()),
        cache_write_input_tokens: Some(0),
        cumulative_watermark: Some(crate::artifacts::RequestUsageWatermark {
            cache_write_input_tokens: Some(0),
            ..crate::artifacts::RequestUsageWatermark::default()
        }),
        incomplete_reasons: vec!["cumulative_counter_reset".to_owned()],
        ..crate::artifacts::RequestUsageRecord::default()
    };
    assert_failed_harness_invocation_persists_usage(StepUsageMetrics::default(), vec![reset]).await;
}

#[tokio::test]
async fn workflow_transcript_normalizes_codex_jsonl_without_touching_raw_logs() {
    let (_temp, target) = temp_git_repo();
    let response = plan_value("stream response");
    let started = serde_json::to_string(&json!({
        "type": "item.started",
        "item": {
            "type": "command_execution",
            "command": "cargo test"
        }
    }))
    .unwrap();
    let completed = serde_json::to_string(&json!({
        "type": "item.completed",
        "item": {
            "type": "command_execution",
            "command": "cargo test",
            "aggregated_output": "running tests\nok\n",
            "exit_code": 0
        }
    }))
    .unwrap();
    let message = serde_json::to_string(&json!({
        "type": "item.completed",
        "item": {
            "type": "agent_message",
            "text": serde_json::to_string(&response).unwrap()
        }
    }))
    .unwrap();
    let split = started.len() / 2;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::stream(
            vec![
                started[..split].to_owned(),
                format!("{}\n{completed}\n{message}\n", &started[split..]),
            ],
            vec!["warn\n".into()],
            response.clone(),
        )],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);

    let outcome = runner
        .start(
            "readonly",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let transcript = fs::read_to_string(store.step_transcript_path("plan")).unwrap();
    assert_eq!(transcript.matches("$ cargo test").count(), 1);
    assert!(transcript.contains("running tests\nok\n"));
    assert!(transcript.contains("exit/status 0"));
    assert_eq!(transcript.matches("Structured response:").count(), 1);
    assert!(!transcript.contains(r#""type":"item.started""#));
    assert!(!transcript.contains(r#""aggregated_output""#));

    let stdout = fs::read_to_string(store.stdout_path("plan")).unwrap();
    assert!(stdout.contains(r#""type":"item.started""#));
    assert!(stdout.contains(r#""aggregated_output":"running tests\nok\n""#));
    assert_eq!(
        fs::read_to_string(store.stderr_path("plan")).unwrap(),
        "warn\n"
    );
}

#[test]
fn custom_and_frozen_implementation_prompts_list_only_scheduled_redacted_tests() {
    const REDACTED_COMMANDS: &str = concat!(
        "- cargo nextest run\n",
        "- verify 'two words' --token '[REDACTED]' '--password=[REDACTED]'\n",
        "- powershell -Command 'verify --token [REDACTED]'"
    );
    let (_temp, target) = temp_git_repo();
    let mut catalog = PromptCatalog::load_for_target(&target).unwrap();
    let id = "workflow.plan_implement_review.implement";
    let custom = "{{plan}}\n\nScheduled commands\n{{test_commands}}";
    let warnings = catalog.validate_draft(id, custom).unwrap();
    catalog
        .save_override(
            id,
            custom.into(),
            crate::prompt_catalog::warning_acknowledgments(custom, &warnings),
        )
        .unwrap();
    let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::new()));
    let configured = TaskOptions::with_run_test_commands([(
        "tests".into(),
        vec![
            vec!["cargo".into(), "nextest".into(), "run".into()],
            vec![
                "verify".into(),
                "two words".into(),
                "--token".into(),
                "secret-value".into(),
                "--password=first-fragment trailing-fragment".into(),
            ],
            vec![
                "powershell".into(),
                "-Command".into(),
                "verify --token 'embedded-fragment with spaces'".into(),
            ],
        ],
    )]);
    for (options, commands) in [
        (configured, REDACTED_COMMANDS),
        (
            TaskOptions::with_run_test_commands([("tests".into(), vec![])]),
            "",
        ),
    ] {
        let prepared = runner
            .prepare_start_with_options(
                "plan_implement_review",
                workflow_input(&target, "task"),
                1,
                options,
            )
            .unwrap();
        let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
        store
            .write_markdown_artifact("plan", "Approved plan")
            .unwrap();
        let mut metadata = store.read_metadata().unwrap();
        let graph = metadata.graph.as_ref().unwrap();
        let implement = graph.step("implement").unwrap();
        assert_eq!(
            render_prompt(implement, graph, &store).unwrap(),
            format!("Approved plan\n\nScheduled commands\n{commands}")
        );

        let snapshot = metadata.prompt_snapshot.as_mut().unwrap();
        snapshot.templates.get_mut(id).unwrap().template = concat!(
            "{{plan}}\n\n{{#if test_commands}}## Tests\n",
            "{{test_commands}}\n\n{{/if}}Original output contract"
        )
        .into();
        store.replace_metadata(&metadata).unwrap();
        let tests = if commands.is_empty() {
            String::new()
        } else {
            format!("## Tests\n{commands}\n\n")
        };
        assert_eq!(
            render_prompt(implement, graph, &store).unwrap(),
            format!("Approved plan\n\n{tests}Original output contract")
        );

        if !commands.is_empty() {
            let mut completed = store.read_metadata().unwrap();
            completed.step_mut("tests").unwrap().status = StepStatus::Completed;
            store.replace_metadata(&completed).unwrap();
            assert_eq!(
                render_prompt(implement, graph, &store).unwrap(),
                "Approved plan\n\nOriginal output contract"
            );
        }
    }
}

#[tokio::test]
async fn run_options_role_overrides_replace_role_profile_for_one_run() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- one"))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::FakeAntigravity, fake.clone());
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(RoleWorkflow) as Box<dyn Workflow>]).unwrap(),
        adapters,
    );

    let outcome = runner
        .start_controlled_with_options(
            "role_workflow",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_role_overrides([(
                HarnessRole::WorkflowPlan,
                HarnessProfile {
                    opencode_agent: None,
                    harness: HarnessKind::FakeAntigravity,
                    model: Some("role-model".to_owned()),
                    effort: Some("max".to_owned()),
                    codex_service_tier: None,
                    codex_sandbox: None,
                    approval_policy: None,
                },
            )]),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness, HarnessKind::FakeAntigravity);
    assert_eq!(requests[0].options.model.as_deref(), Some("role-model"));
    assert_eq!(requests[0].options.effort.as_deref(), Some("max"));

    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let audit = store.read_harness_invocations("plan").unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].harness, HarnessKind::FakeAntigravity);
    assert_eq!(audit[0].role, Some(HarnessRole::WorkflowPlan));
    assert_eq!(audit[0].requested_model.as_deref(), Some("role-model"));
    assert_eq!(audit[0].requested_effort.as_deref(), Some("max"));
    assert_eq!(audit[0].status, HarnessInvocationStatus::Completed);
}

#[tokio::test]
async fn codex_role_default_effort_applies_to_workflow_launch() {
    for (preset, effort) in [("cheap", "low"), ("balance", "high"), ("quality", "high")] {
        let (_temp, target) = temp_git_repo();
        write_tui_config(
            &target,
            &json!({"onboarding":{"model_preset":preset}}).to_string(),
        );
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "plan".into(),
            vec![FakeAction::json(json!({"passed": true, "summary": "ok"}))],
        )]));
        let runner = fake_runner(Box::new(RoleWorkflow), fake.clone());

        let outcome = runner
            .start_controlled(
                "role_workflow",
                workflow_input(&target, "test"),
                1,
                TaskControl::default(),
            )
            .await
            .unwrap();

        assert_eq!(outcome.status, TaskStatus::Completed);
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].harness, HarnessKind::Codex);
        assert_eq!(requests[0].harness_role, Some(HarnessRole::WorkflowPlan));
        assert_eq!(requests[0].options.model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(requests[0].options.effort.as_deref(), Some(effort));

        let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
        let audit = store.read_harness_invocations("plan").unwrap();
        assert_eq!(audit[0].requested_effort.as_deref(), Some(effort));
    }
}

#[tokio::test]
async fn run_options_step_harness_override_wins_over_role_override() {
    let (_temp, target) = temp_git_repo();
    let fake_codex = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- codex"))],
    )]));
    let fake_antigravity = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- antigravity"))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::FakeCodex, fake_codex.clone());
    adapters.insert(HarnessKind::FakeAntigravity, fake_antigravity.clone());
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(RoleWorkflow) as Box<dyn Workflow>]).unwrap(),
        adapters,
    );

    let outcome = runner
        .start_controlled_with_options(
            "role_workflow",
            WorkflowInput {
                user_prompt: "test".into(),
                target,
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_runtime_overrides(
                [(
                    "plan".to_owned(),
                    StepHarnessOverride {
                        role_selection: None,
                        follow_opencode_role: false,
                        harness: Some(HarnessKind::FakeAntigravity),
                        model: Some("node-model".to_owned()),
                        effort: Some("max".to_owned()),
                        codex_service_tier: None,
                        codex_sandbox: None,
                        approval_policy: None,
                        skill: None,
                    },
                )],
                [],
                [(
                    HarnessRole::WorkflowPlan,
                    HarnessProfile {
                        opencode_agent: None,
                        harness: HarnessKind::FakeCodex,
                        model: Some("role-model".to_owned()),
                        effort: Some("low".to_owned()),
                        codex_service_tier: None,
                        codex_sandbox: None,
                        approval_policy: None,
                    },
                )],
            ),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert!(fake_codex.requests().is_empty());
    let requests = fake_antigravity.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness, HarnessKind::FakeAntigravity);
    assert_eq!(requests[0].options.model.as_deref(), Some("node-model"));
    assert_eq!(requests[0].options.effort.as_deref(), Some("max"));
}
