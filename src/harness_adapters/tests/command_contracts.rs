use super::support::*;

#[tokio::test(flavor = "current_thread")]
async fn real_adapters_record_default_command_contracts() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let claude = ClaudeAdapter;
    let open_code = OpenCodeAdapter;

    let response = execute_adapter(
        &codex,
        HarnessKind::Codex,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap_or_else(|error| panic!("{error:#}; records={:?}", shim.records()));
    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "codex", "ok": true})))
    );

    let response = execute_adapter(
        &claude,
        HarnessKind::Claude,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap_or_else(|error| panic!("{error:#}; records={:?}", shim.records()));
    assert_eq!(
        response.output,
        Some(HarnessOutput::Json(json!({"harness": "claude", "ok": true})))
    );

    let response = execute_adapter_with_role(
        &open_code,
        HarnessKind::OpenCode,
        Some(HarnessRole::Git),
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
        Some(HarnessOutput::Json(
            json!({"harness": "opencode", "ok": true})
        ))
    );

    let cwd_arg = cwd.as_str().to_owned();
    let records = shim.records();
    assert_eq!(records.len(), 3);
    assert_eq!(
        records
            .iter()
            .map(|record| record.harness.as_str())
            .collect::<Vec<_>>(),
        ["codex", "claude", "opencode"]
    );
    assert_codex_app_server_record(&records[0], &cwd);
    assert_record(
        &records[1],
        "claude",
        &cwd,
        arg_vec(&[
            "-p",
            TEST_PROMPT,
            "--output-format",
            "json",
            "--json-schema",
            "{}",
        ]),
    );
    let open_code_prompt = prompt_with_schema(TEST_PROMPT, &json!({})).unwrap();
    assert_record(
        &records[2],
        "opencode",
        &cwd,
        arg_vec(&[
            "run",
            "--format",
            "json",
            "--dir",
            &cwd_arg,
            &open_code_prompt,
        ]),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapters_translate_skill_prompts_before_schema_wrapping() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    fs::create_dir_all(cwd.join(".agents/skills/grill-me")).unwrap();
    fs::write(cwd.join(".agents/skills/grill-me/SKILL.md"), "grill").unwrap();
    let codex = CodexAdapter;
    let claude = ClaudeAdapter;
    let open_code = OpenCodeAdapter;

    execute_adapter_with_format(
        &codex,
        HarnessKind::Codex,
        None,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
        Some("grill-me".to_owned()),
        StepArtifactFormat::Json,
    )
    .await
    .unwrap();
    execute_adapter_with_format(
        &claude,
        HarnessKind::Claude,
        None,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
        Some("grill-me".to_owned()),
        StepArtifactFormat::Json,
    )
    .await
    .unwrap();
    execute_adapter_with_format(
        &open_code,
        HarnessKind::OpenCode,
        Some(HarnessRole::Git),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
        Some("grill-me".to_owned()),
        StepArtifactFormat::Json,
    )
    .await
    .unwrap();

    let records = shim.records();
    assert_codex_app_server_record(&records[0], &cwd);
    assert_eq!(records[1].args[1], "/grill-me test prompt");
    let open_code_prompt = prompt_with_schema("/grill-me test prompt", &json!({})).unwrap();
    assert_eq!(records[2].args.last().unwrap(), &open_code_prompt);
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapters_record_override_command_contracts() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let claude = ClaudeAdapter;
    let open_code = OpenCodeAdapter;

    let codex_response = execute_adapter(
        &codex,
        HarnessKind::Codex,
        &cwd,
        HarnessOptions {
            model: Some("codex-model".into()),
            effort: Some("medium".into()),
            codex_sandbox: Some(CodexSandboxMode::DangerFullAccess),
            approval_policy: None,
        },
        StepMode::Mutating,
        PermissionPosture::WorkspaceWrite,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    let codex_actual = codex_response.actual_invocation.unwrap();
    assert_eq!(codex_actual.effort.as_deref(), Some("medium"));

    execute_adapter(
        &claude,
        HarnessKind::Claude,
        &cwd,
        HarnessOptions {
            model: Some("claude-model".into()),
            effort: Some("max".into()),
            codex_sandbox: None,
            approval_policy: None,
        },
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    execute_adapter_with_role(
        &open_code,
        HarnessKind::OpenCode,
        Some(HarnessRole::Git),
        &cwd,
        HarnessOptions {
            model: Some("opencode-model".into()),
            effort: Some("review".into()),
            codex_sandbox: None,
            approval_policy: None,
        },
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let cwd_arg = cwd.as_str().to_owned();
    let records = shim.records();
    assert_eq!(records.len(), 3);
    assert_codex_app_server_record(&records[0], &cwd);
    assert_record(
        &records[1],
        "claude",
        &cwd,
        arg_vec(&[
            "-p",
            TEST_PROMPT,
            "--model",
            "claude-model",
            "--effort",
            "max",
            "--output-format",
            "json",
            "--json-schema",
            "{}",
        ]),
    );
    let open_code_prompt = prompt_with_schema(TEST_PROMPT, &json!({})).unwrap();
    assert_record(
        &records[2],
        "opencode",
        &cwd,
        arg_vec(&[
            "run",
            "--format",
            "json",
            "--dir",
            &cwd_arg,
            "--model",
            "opencode-model",
            "--variant",
            "review",
            &open_code_prompt,
        ]),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapters_record_role_specific_command_contracts() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    fs::create_dir_all(cwd.join(".opencode/commands")).unwrap();
    fs::write(cwd.join(".opencode/commands/review.md"), "review").unwrap();
    let codex = CodexAdapter;
    let claude = ClaudeAdapter;
    let open_code = OpenCodeAdapter;

    execute_adapter_with_role(
        &claude,
        HarnessKind::Claude,
        Some(HarnessRole::WorkflowPlan),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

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

    execute_adapter_with_role(
        &open_code,
        HarnessKind::OpenCode,
        Some(HarnessRole::WorkflowPlan),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    execute_adapter_with_role(
        &open_code,
        HarnessKind::OpenCode,
        Some(HarnessRole::WorkflowReview),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let cwd_arg = cwd.as_str().to_owned();
    let open_code_prompt = prompt_with_schema(TEST_PROMPT, &json!({})).unwrap();
    let records = shim.records();
    assert_eq!(records.len(), 4);
    assert_record(
        &records[0],
        "claude",
        &cwd,
        arg_vec(&[
            "-p",
            TEST_PROMPT,
            "--permission-mode",
            "plan",
            "--output-format",
            "json",
            "--json-schema",
            "{}",
        ]),
    );
    assert_codex_app_server_record(&records[1], &cwd);
    assert_record(
        &records[2],
        "opencode",
        &cwd,
        arg_vec(&[
            "run",
            "--agent",
            "plan",
            "--format",
            "json",
            "--dir",
            &cwd_arg,
            &open_code_prompt,
        ]),
    );
    assert_record(
        &records[3],
        "opencode",
        &cwd,
        arg_vec(&[
            "run",
            "--command",
            "review",
            "--agent",
            "plan",
            "--format",
            "json",
            "--dir",
            &cwd_arg,
            &open_code_prompt,
        ]),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn native_workflow_plan_markdown_uses_harness_output() {
    let shim = HarnessCliShim::new(ShimMode::SuccessText);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;
    let open_code = OpenCodeAdapter;

    let claude_response = execute_adapter_with_format(
        &claude,
        HarnessKind::Claude,
        Some(HarnessRole::WorkflowPlan),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
        None,
        StepArtifactFormat::Markdown,
    )
    .await
    .unwrap();
    assert_eq!(
        claude_response
            .output
            .as_ref()
            .and_then(HarnessOutput::markdown),
        Some("markdown output from claude")
    );

    let open_code_response = execute_adapter_with_format(
        &open_code,
        HarnessKind::OpenCode,
        Some(HarnessRole::WorkflowPlan),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
        None,
        StepArtifactFormat::Markdown,
    )
    .await
    .unwrap();
    assert_eq!(
        open_code_response
            .output
            .as_ref()
            .and_then(HarnessOutput::markdown),
        Some("markdown output from opencode")
    );

    let cwd_arg = cwd.as_str().to_owned();
    let records = shim.records();
    assert_eq!(records.len(), 2);
    assert_record(
        &records[0],
        "claude",
        &cwd,
        arg_vec(&["-p", TEST_PROMPT, "--permission-mode", "plan"]),
    );
    assert_record(
        &records[1],
        "opencode",
        &cwd,
        arg_vec(&["run", "--agent", "plan", "--dir", &cwd_arg, TEST_PROMPT]),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn opencode_workflow_review_requires_review_command_file() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let open_code = OpenCodeAdapter;

    let error = execute_adapter_with_role(
        &open_code,
        HarnessKind::OpenCode,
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
    assert!(message.contains("OpenCode workflow review requires"));
    assert!(message.contains(".opencode/commands/review.md"));
    assert!(shim.records().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_workflow_plan_uses_app_server() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;

    let response = execute_adapter_with_role(
        &codex,
        HarnessKind::Codex,
        Some(HarnessRole::WorkflowPlan),
        &cwd,
        HarnessOptions {
            model: Some("codex-model".into()),
            effort: Some("high".into()),
            codex_sandbox: None,
            approval_policy: None,
        },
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
    let actual = response.actual_invocation.unwrap();
    assert_eq!(actual.thread_id.as_deref(), Some("thread_fake"));
    assert_eq!(actual.turn_id.as_deref(), Some("turn_fake_1"));
    assert_eq!(actual.model.as_deref(), Some("shim-codex"));
    assert_eq!(actual.effort.as_deref(), Some("high"));
    assert_eq!(actual.provider.as_deref(), Some("openai"));
    let records = shim.records();
    assert_eq!(records.len(), 1);
    assert_codex_app_server_record(&records[0], &cwd);
}

#[test]
fn codex_headless_pty_command_is_retired() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let request = harness_request_for_command_contract(
        cwd.clone(),
        Some(HarnessRole::WorkflowPlan),
        HarnessOptions::default(),
        PermissionPosture::WorkspaceWrite,
        StepArtifactFormat::Json,
    );
    let error = headless_command(&request).unwrap_err();
    assert!(format!("{error:#}").contains("replaced by codex app-server --stdio"));
}

#[test]
fn antigravity_headless_args_map_models_and_permission_flags() {
    let (_temp, cwd) = temp_utf8_dir();
    let mut request = harness_request_for_command_contract(
        cwd,
        Some(HarnessRole::WorkflowPlan),
        HarnessOptions {
            model: Some("Gemini 3.5 Flash".to_owned()),
            effort: Some("High".to_owned()),
            codex_sandbox: None,
            approval_policy: Some(ApprovalPolicy::AskUser),
        },
        PermissionPosture::ReadOnly,
        StepArtifactFormat::Json,
    );
    request.harness = HarnessKind::Antigravity;

    assert_eq!(
        antigravity_headless_args(&request),
        ["--model", "Gemini 3.5 Flash (High)", "--sandbox"]
    );

    request.permission = PermissionPosture::WorkspaceWrite;
    assert_eq!(
        antigravity_headless_args(&request),
        ["--model", "Gemini 3.5 Flash (High)"]
    );

    request.options.approval_policy = Some(ApprovalPolicy::FullAccess);
    assert_eq!(
        antigravity_headless_args(&request),
        [
            "--model",
            "Gemini 3.5 Flash (High)",
            "--dangerously-skip-permissions"
        ]
    );
}

#[test]
fn backend_resolver_covers_full_current_role_matrix() {
    let all_roles = [
        None,
        Some(HarnessRole::Git),
        Some(HarnessRole::ConflictResolution),
        Some(HarnessRole::LegacyTriage),
        Some(HarnessRole::WorkflowPlan),
        Some(HarnessRole::WorkflowImplement),
        Some(HarnessRole::WorkflowReview),
    ];
    let assert_backend =
        |harness: HarnessKind, role: Option<HarnessRole>, expected: ResolvedHarnessBackend| {
            assert_eq!(
                resolve_harness_backend(harness, role).unwrap(),
                expected,
                "{harness:?} {role:?}"
            );
        };
    let assert_unsupported = |harness: HarnessKind, role: Option<HarnessRole>| {
        let error = resolve_harness_backend(harness, role).unwrap_err();
        assert!(
            format!("{error:#}").contains("does not support"),
            "{harness:?} {role:?}: {error:#}"
        );
    };

    for role in all_roles {
        assert_unsupported(HarnessKind::Codex, role);
    }

    for (role, expected) in [
        (None, ResolvedHarnessBackend::NativeCli),
        (Some(HarnessRole::Git), ResolvedHarnessBackend::NativeCli),
        (
            Some(HarnessRole::ConflictResolution),
            ResolvedHarnessBackend::NativeCli,
        ),
        (Some(HarnessRole::LegacyTriage), ResolvedHarnessBackend::NativeCli),
        (
            Some(HarnessRole::WorkflowPlan),
            ResolvedHarnessBackend::NativeCli,
        ),
        (
            Some(HarnessRole::WorkflowImplement),
            ResolvedHarnessBackend::NativeCli,
        ),
        (
            Some(HarnessRole::WorkflowReview),
            ResolvedHarnessBackend::HeadlessPty,
        ),
    ] {
        assert_backend(HarnessKind::Claude, role, expected);
    }

    for role in all_roles {
        assert_backend(
            HarnessKind::Antigravity,
            role,
            ResolvedHarnessBackend::HeadlessPty,
        );
    }

    for (role, expected) in [
        (None, Some(ResolvedHarnessBackend::Prompt)),
        (Some(HarnessRole::Git), Some(ResolvedHarnessBackend::Prompt)),
        (Some(HarnessRole::ConflictResolution), None),
        (Some(HarnessRole::LegacyTriage), None),
        (
            Some(HarnessRole::WorkflowPlan),
            Some(ResolvedHarnessBackend::NativeCli),
        ),
        (Some(HarnessRole::WorkflowImplement), None),
        (
            Some(HarnessRole::WorkflowReview),
            Some(ResolvedHarnessBackend::NativeCli),
        ),
    ] {
        if let Some(expected) = expected {
            assert_backend(HarnessKind::OpenCode, role, expected);
        } else {
            assert_unsupported(HarnessKind::OpenCode, role);
        }
    }

    assert_backend(
        HarnessKind::FakeClaude,
        Some(HarnessRole::WorkflowReview),
        ResolvedHarnessBackend::HeadlessPty,
    );
    assert_backend(
        HarnessKind::FakeOpenCode,
        Some(HarnessRole::Git),
        ResolvedHarnessBackend::Prompt,
    );
}

#[tokio::test(flavor = "current_thread")]
async fn opencode_no_role_uses_prompt_run_without_role_flags() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let open_code = OpenCodeAdapter;

    execute_adapter(
        &open_code,
        HarnessKind::OpenCode,
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let cwd_arg = cwd.as_str().to_owned();
    let records = shim.records();
    let open_code_prompt = prompt_with_schema(TEST_PROMPT, &json!({})).unwrap();
    assert_eq!(records.len(), 1);
    assert_record(
        &records[0],
        "opencode",
        &cwd,
        arg_vec(&[
            "run",
            "--format",
            "json",
            "--dir",
            &cwd_arg,
            &open_code_prompt,
        ]),
    );
    assert!(!records[0].args.iter().any(|arg| arg == "--agent"));
    assert!(!records[0].args.iter().any(|arg| arg == "--command"));
}

#[tokio::test(flavor = "current_thread")]
async fn opencode_commit_message_auto_uses_prompt_run_without_role_flags() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let open_code = OpenCodeAdapter;

    execute_adapter_with_role(
        &open_code,
        HarnessKind::OpenCode,
        Some(HarnessRole::Git),
        &cwd,
        HarnessOptions::default(),
        StepMode::ReadOnly,
        PermissionPosture::ReadOnly,
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let cwd_arg = cwd.as_str().to_owned();
    let records = shim.records();
    let open_code_prompt = prompt_with_schema(TEST_PROMPT, &json!({})).unwrap();
    assert_eq!(records.len(), 1);
    assert_record(
        &records[0],
        "opencode",
        &cwd,
        arg_vec(&[
            "run",
            "--format",
            "json",
            "--dir",
            &cwd_arg,
            &open_code_prompt,
        ]),
    );
    assert!(!records[0].args.iter().any(|arg| arg == "--agent"));
    assert!(!records[0].args.iter().any(|arg| arg == "--command"));
}
