use super::support::*;

#[tokio::test(flavor = "current_thread")]
async fn real_adapters_record_default_command_contracts() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let claude = ClaudeAdapter;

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

    let records = shim.records();
    assert_eq!(records.len(), 2);
    assert_eq!(
        records
            .iter()
            .map(|record| record.harness.as_str())
            .collect::<Vec<_>>(),
        ["codex", "claude"]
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
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapters_translate_skill_prompts_before_schema_wrapping() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    fs::create_dir_all(cwd.join(".agents/skills/grill-me")).unwrap();
    fs::write(cwd.join(".agents/skills/grill-me/SKILL.md"), "grill").unwrap();
    let codex = CodexAdapter;
    let claude = ClaudeAdapter;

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

    let records = shim.records();
    assert_codex_app_server_record(&records[0], &cwd);
    assert_eq!(records[1].args[1], "/grill-me test prompt");
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapters_record_override_command_contracts() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let claude = ClaudeAdapter;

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

    let records = shim.records();
    assert_eq!(records.len(), 2);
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
}

#[tokio::test(flavor = "current_thread")]
async fn real_adapters_record_role_specific_command_contracts() {
    let shim = HarnessCliShim::new(ShimMode::SuccessJson);
    let cwd = workdir(&shim);
    let codex = CodexAdapter;
    let claude = ClaudeAdapter;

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

    let records = shim.records();
    assert_eq!(records.len(), 2);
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
}

#[tokio::test(flavor = "current_thread")]
async fn native_workflow_plan_markdown_uses_harness_output() {
    let shim = HarnessCliShim::new(ShimMode::SuccessText);
    let cwd = workdir(&shim);
    let claude = ClaudeAdapter;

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

    let records = shim.records();
    assert_eq!(records.len(), 1);
    assert_record(
        &records[0],
        "claude",
        &cwd,
        arg_vec(&["-p", TEST_PROMPT, "--permission-mode", "plan"]),
    );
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
            ResolvedHarnessBackend::Acp,
        );
    }

    assert_backend(
        HarnessKind::FakeClaude,
        Some(HarnessRole::WorkflowReview),
        ResolvedHarnessBackend::HeadlessPty,
    );
}
